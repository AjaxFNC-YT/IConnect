use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context, Result, anyhow};
use idevice::{
    IdeviceService,
    provider::UsbmuxdProvider,
    remote_pairing::{
        PeerDevice, RemotePairingClient, RemotePairingLockdownService, RpPairingFile, RpPairingSocket,
        connect_tls_psk_tunnel_native,
    },
    tcp::adapter::Adapter,
};
use serde::{Deserialize, Serialize};
use tokio::{net::TcpStream, task::JoinSet, time::timeout};

use super::{Link, Phone, Progress, Report, Step, Trouble};

const SERVICE: &str = "_remotepairing._tcp.local.";
const USUAL_PORTS: std::ops::RangeInclusive<u16> = 49152..=49156;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Known {
    udid: String,
    name: String,
    ios: String,
    last_address: Option<IpAddr>,
    screen: Option<(u32, u32)>,
}

fn folder() -> PathBuf {
    crate::config::data_dir().join("phones")
}

fn key_path(udid: &str) -> PathBuf {
    folder().join(format!("{udid}.plist"))
}

impl Known {
    fn all() -> Vec<Self> {
        let Ok(entries) = std::fs::read_dir(folder()) else { return Vec::new() };
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok())
            .collect()
    }

    fn save(&self) -> Result<()> {
        std::fs::write(folder().join(format!("{}.json", self.udid)), serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

fn save_key(udid: &str, key: &RpPairingFile) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(key_path(udid))?, &key.to_bytes())?;
    Ok(())
}

pub async fn prepare(provider: &UsbmuxdProvider, phone: &Phone, computer_id: &str) -> Result<()> {
    std::fs::create_dir_all(folder())?;
    let last_address = Known::all().into_iter().find(|k| k.udid == phone.udid).and_then(|k| k.last_address);
    if !key_path(&phone.udid).exists() {
        let service = RemotePairingLockdownService::connect(provider).await?;
        let mut client = service.into_client(computer_id)?;
        let mut key = RpPairingFile::generate(computer_id);
        timeout(Duration::from_secs(10), client.connect(&mut key, async || "000000".into()))
            .await
            .context("the iPhone didn't answer")??;
        save_key(&phone.udid, &key)?;
    }
    Known {
        udid: phone.udid.clone(),
        name: phone.name.clone(),
        ios: phone.ios.clone(),
        last_address,
        screen: phone.screen,
    }
    .save()
}

pub async fn connect(computer_id: &str, report: Report<'_>) -> Result<Option<Link>, Trouble> {
    let mut phones = Vec::new();
    for known in Known::all() {
        if let Ok(key) = RpPairingFile::read_from_file(key_path(&known.udid)).await {
            phones.push((known, key));
        }
    }
    if phones.is_empty() {
        return Ok(None);
    }
    let Some((index, address, stream)) = find(&phones).await else { return Ok(None) };
    let (mut known, mut key) = phones.swap_remove(index);
    report(Progress::Step(Step::Tunnel));

    let mut client = RemotePairingClient::new(RpPairingSocket::new(stream), computer_id);
    let verify = async {
        client.attempt_pair_verify().await?;
        client.validate_pairing(&mut key).await?;
        client.create_tcp_listener().await
    };
    let port = match timeout(Duration::from_secs(8), verify).await {
        Ok(Ok(port)) => port,
        failure => {
            known.last_address = None;
            let _ = known.save();
            return Err(match failure {
                Ok(Err(error)) => error.into(),
                _ => anyhow!("the iPhone stopped answering").into(),
            });
        }
    };
    let stream = dial(SocketAddr::new(address.ip(), port)).await?;
    let tunnel = connect_tls_psk_tunnel_native(stream, client.encryption_key()).await?;
    let info = &tunnel.info;
    let (ours, theirs) = (
        info.client_address.parse().context("odd tunnel address")?,
        info.server_address.parse().context("odd tunnel address")?,
    );
    let (mtu, rsd_port) = (info.mtu as usize, info.server_rsd_port);
    let mut adapter = Adapter::new(Box::new(tunnel.into_inner()), ours, theirs);
    adapter.set_mss(mtu.min(8192).saturating_sub(60));

    known.last_address = Some(address.ip());
    if let Err(error) = known.save() {
        tracing::warn!("couldn't remember the phone's address: {error:#}");
    }
    let phone = Phone { udid: known.udid, name: known.name, ios: known.ios, wireless: true, screen: known.screen };
    Link::open(phone, adapter.to_async_handle(), rsd_port, report).await.map(Some)
}

async fn dial(address: SocketAddr) -> Result<TcpStream> {
    let stream = timeout(Duration::from_secs(3), TcpStream::connect(address)).await??;
    stream.set_nodelay(true)?;
    Ok(stream)
}

async fn find(phones: &[(Known, RpPairingFile)]) -> Option<(usize, SocketAddr, TcpStream)> {
    let mut attempts = JoinSet::new();
    let mut try_address = |index: usize, address: SocketAddr| {
        attempts.spawn(async move { anyhow::Ok((index, address, dial(address).await?)) });
    };
    for (index, (known, _)) in phones.iter().enumerate() {
        if let Some(ip) = known.last_address {
            USUAL_PORTS.for_each(|port| try_address(index, SocketAddr::new(ip, port)));
        }
    }

    let daemon = mdns_sd::ServiceDaemon::new().ok();
    let found = daemon.as_ref().and_then(|d| d.browse(SERVICE).ok());
    let deadline = tokio::time::sleep(Duration::from_secs(4));
    tokio::pin!(deadline);
    let result = loop {
        tokio::select! {
            _ = &mut deadline => break None,
            Some(Ok(Ok(hit))) = attempts.join_next() => break Some(hit),
            Some(event) = next_event(found.as_ref()) => {
                let mdns_sd::ServiceEvent::ServiceResolved(service) = event else { continue };
                let Some(index) = phones.iter().position(|(_, key)| announced_by(&service, key)) else { continue };
                for ip in service.get_addresses() {
                    let ip = ip.to_ip_addr();
                    if !matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local()) {
                        attempts.spawn({
                            let address = SocketAddr::new(ip, service.get_port());
                            async move { anyhow::Ok((index, address, dial(address).await?)) }
                        });
                    }
                }
            }
        }
    };
    if let Some(daemon) = daemon {
        let _ = daemon.shutdown();
    }
    result
}

async fn next_event(events: Option<&mdns_sd::Receiver<mdns_sd::ServiceEvent>>) -> Option<mdns_sd::ServiceEvent> {
    match events {
        Some(events) => events.recv_async().await.ok(),
        None => None,
    }
}

fn announced_by(service: &mdns_sd::ResolvedService, key: &RpPairingFile) -> bool {
    let text = |name| service.get_property_val_str(name);
    let (Some(irk), Some(id), Some(tag)) = (key.alt_irk(), text("identifier"), text("authTag")) else {
        return false;
    };
    PeerDevice::validate_auth_tag(irk, id, tag)
}

pub fn forget_all() -> Result<usize> {
    let count = Known::all().len();
    match std::fs::remove_dir_all(folder()) {
        Ok(()) => Ok(count),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(anyhow!(e).context("removing saved phones")),
    }
}

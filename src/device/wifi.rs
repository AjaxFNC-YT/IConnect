use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};
use idevice::{
    IdeviceService,
    amfi::AmfiClient,
    lockdown::LockdownClient,
    provider::UsbmuxdProvider,
    remote_pairing::{
        PAIRABLE_HOST_SERVICE_TYPE, PairableHost, PairableHostInfo, PeerDevice, RemotePairingClient,
        RemotePairingLockdownService, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native,
    },
    tcp::adapter::Adapter,
};
use serde::{Deserialize, Serialize};
use tokio::{
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};

use super::{Link, Need, Phone, Progress, Report, Step, Trouble, usb};

const SERVICE: &str = "_remotepairing._tcp.local.";
const USUAL_PORTS: std::ops::RangeInclusive<u16> = 49152..=49156;

pub const PAIRING_PORT: u16 = 27127;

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

pub async fn pair(computer_id: &str, report: Report<'_>) -> Result<(), Trouble> {
    let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, PAIRING_PORT)).await {
        Ok(listener) => listener,
        Err(_) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await?,
    };
    let mut host = PairableHostInfo::generate(crate::config::computer_name(), "Mac17,7");
    let key = RpPairingFile::generate(computer_id);
    host.identifier = key.identifier.clone();
    let _offer = Offer::start(&host, &key.identifier, listener.local_addr()?.port())?;
    loop {
        report(Progress::Need(Need::PickComputer));
        let (stream, address) = listener.accept().await?;
        tracing::info!("a phone wants to pair");
        let mut key = key.clone();
        let mut conversation = PairableHost::new(RpPairingSocket::new_device(stream), host.clone());
        let answer = conversation.accept(&mut key, |code| {
            report(Progress::Need(Need::TypeCode(code)));
            std::future::ready(())
        });
        let peer = match timeout(Duration::from_secs(180), answer).await {
            Ok(Ok(peer)) => peer,
            Ok(Err(error)) => {
                tracing::warn!("pairing failed: {error}");
                continue;
            }
            Err(_) => continue,
        };
        remember(peer, &key, address.ip())?;
        tokio::time::sleep(Duration::from_millis(500)).await;
        return Ok(());
    }
}

fn remember(peer: PeerDevice, key: &RpPairingFile, address: IpAddr) -> Result<()> {
    let udid = peer.remotepairing_udid;
    ensure!(is_udid(&udid), "the iPhone sent an odd identifier");
    std::fs::create_dir_all(folder())?;
    save_key(&udid, key)?;
    Known { udid, name: peer.name, ios: String::new(), last_address: Some(address), screen: None }.save()
}

fn is_udid(text: &str) -> bool {
    (1..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

struct Offer(mdns_sd::ServiceDaemon);

impl Offer {
    fn start(host: &PairableHostInfo, identifier: &str, port: u16) -> Result<Self> {
        let offer = Self(mdns_sd::ServiceDaemon::new().context("announcing this computer")?);
        offer.0.set_service_name_len_max(30)?;
        offer.0.disable_interface(mdns_sd::IfKind::IPv6)?;
        let details = host.mdns_txt_records(identifier);
        let details: Vec<_> = details.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let machine = format!("iconnect-{}.local.", &identifier[..8]);
        let service =
            mdns_sd::ServiceInfo::new(PAIRABLE_HOST_SERVICE_TYPE, identifier, &machine, "", port, &details[..])?
                .enable_addr_auto();
        offer.0.register(service)?;
        Ok(offer)
    }
}

impl Drop for Offer {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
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
    let phone =
        Phone { udid: known.udid.clone(), name: known.name, ios: known.ios, wireless: true, screen: known.screen };
    let mut link = Link::open(phone, adapter.to_async_handle(), rsd_port).await?;
    if link.phone.screen.is_none() || !link.can_mirror() {
        let mut lockdown: LockdownClient = link.service().await?;
        link.phone = Phone { wireless: true, ..usb::describe(&mut lockdown, &known.udid).await? };
        let Phone { udid, name, ios, screen, .. } = link.phone.clone();
        if let Err(error) = (Known { udid, name, ios, screen, last_address: known.last_address }).save() {
            tracing::warn!("couldn't remember the phone: {error:#}");
        }
    }
    if !link.can_mirror() {
        developer_mode(&link).await?;
        link.get_ready(rsd_port, report).await?;
    }
    Ok(Some(link))
}

async fn developer_mode(link: &Link) -> Result<(), Trouble> {
    if link.service::<AmfiClient>().await?.get_developer_mode_status().await? {
        return Ok(());
    }
    link.service::<AmfiClient>().await?.reveal_developer_mode_option_in_ui().await?;
    Err(Trouble::Need(Need::DeveloperMode))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_from_the_network_stay_inside_the_folder() {
        assert!(is_udid("00008140-000A1B2C3D4E5F60"));
        for bad in ["", "../../.bashrc", "a/b", "a\\b", "C:x", "a.b"] {
            assert!(!is_udid(bad), "{bad:?}");
        }
    }
}

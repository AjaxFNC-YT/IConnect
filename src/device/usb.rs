use std::time::Duration;

use anyhow::{Context, anyhow};
use idevice::{
    IdeviceError, IdeviceService,
    amfi::AmfiClient,
    core_device_proxy::CoreDeviceProxy,
    lockdown::LockdownClient,
    provider::{IdeviceProvider, UsbmuxdProvider},
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
};

use super::{Link, Need, OLDEST_IOS, Phone, Progress, Report, Step, Trouble, wifi};

const LABEL: &str = "IConnect";

async fn mux() -> Result<(UsbmuxdAddr, UsbmuxdConnection), Trouble> {
    let address = UsbmuxdAddr::from_env_var().context("USBMUXD_SOCKET_ADDRESS isn't a valid address")?;
    match address.connect(0).await {
        Ok(connection) => Ok((address, connection)),
        Err(error) => {
            tracing::debug!("no usbmuxd: {error}");
            Err(Trouble::Need(Need::UsbService))
        }
    }
}

pub async fn devices() -> Result<Vec<UsbmuxdDevice>, Trouble> {
    let (_, mut mux) = mux().await?;
    let mut devices = mux.get_devices().await?;
    devices.retain(|d| d.connection_type == Connection::Usb);
    Ok(devices)
}

pub async fn connect(computer_id: &str, report: Report<'_>) -> Result<Link, Trouble> {
    let device = devices().await?.into_iter().next().ok_or(Trouble::Need(Need::PlugIn))?;
    let (address, _) = mux().await?;
    let provider = device.to_provider(address, LABEL);

    let mut lockdown = trusted(&provider, report).await?;
    let phone = describe(&mut lockdown, &device.udid).await?;
    developer_mode(&provider, &mut lockdown).await?;
    drop(lockdown);

    report(Progress::Step(Step::Tunnel));
    let proxy = CoreDeviceProxy::connect(&provider).await?;
    let rsd_port = proxy.tunnel_info().server_rsd_port;
    let adapter = proxy.create_software_tunnel()?.to_async_handle();
    let mut link = Link::open(phone, adapter, rsd_port).await?;
    link.get_ready(rsd_port, report).await?;

    if let Err(error) = wifi::prepare(&provider, &link.phone, computer_id).await {
        tracing::warn!("couldn't set up Wi-Fi: {error}");
    }
    Ok(link)
}

async fn trusted(provider: &UsbmuxdProvider, report: Report<'_>) -> Result<LockdownClient, Trouble> {
    if let Ok(record) = provider.get_pairing_file().await {
        let mut lockdown = LockdownClient::connect(provider).await?;
        match lockdown.start_session(&record).await {
            Ok(_) => return Ok(lockdown),
            Err(IdeviceError::InvalidHostID) => {}
            Err(error) => return Err(error.into()),
        }
    }

    let (_, mut mux) = mux().await?;
    let buid = mux.get_buid().await?;
    let host_id = uuid::Uuid::new_v4().to_string().to_uppercase();
    let name = crate::config::computer_name();
    let mut asking = LockdownClient::connect(provider).await?;
    let record = {
        let ask = asking.pair(host_id, buid, Some(&name));
        tokio::pin!(ask);
        match tokio::time::timeout(Duration::from_millis(1500), &mut ask).await {
            Ok(answer) => answer?,
            Err(_) => {
                report(Progress::Need(Need::Trust));
                tokio::time::timeout(Duration::from_secs(120), ask).await.map_err(|_| Trouble::Need(Need::Trust))??
            }
        }
    };
    let bytes = record.clone().serialize()?;
    mux.save_pair_record(&provider.udid, bytes).await?;

    let mut lockdown = LockdownClient::connect(provider).await?;
    lockdown.start_session(&record).await?;
    Ok(lockdown)
}

pub(super) async fn describe(lockdown: &mut LockdownClient, udid: &str) -> Result<Phone, Trouble> {
    let mut text = async |key: &str| -> Result<String, IdeviceError> {
        Ok(lockdown.get_value(Some(key), None).await?.as_string().unwrap_or_default().to_owned())
    };
    let mut phone = Phone {
        udid: udid.to_owned(),
        name: text("DeviceName").await?,
        ios: text("ProductVersion").await?,
        wireless: false,
        screen: None,
    };
    let major: u32 = phone
        .ios
        .split('.')
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| anyhow!("the iPhone reported an odd iOS version: {:?}", phone.ios))?;
    if major < OLDEST_IOS {
        return Err(Trouble::Need(Need::NewerIos(phone.ios)));
    }
    let mut pixels = async |key: &str| {
        let value = lockdown.get_value(Some(key), Some("com.apple.mobile.iTunes")).await.ok()?;
        u32::try_from(value.as_unsigned_integer()?).ok()
    };
    phone.screen = pixels("ScreenWidth").await.zip(pixels("ScreenHeight").await);
    Ok(phone)
}

async fn developer_mode(provider: &UsbmuxdProvider, lockdown: &mut LockdownClient) -> Result<(), Trouble> {
    let status = lockdown.get_value(Some("DeveloperModeStatus"), Some("com.apple.security.mac.amfi")).await;
    if status.is_ok_and(|v| v.as_boolean() == Some(true)) {
        return Ok(());
    }
    let mut amfi = AmfiClient::connect(provider).await?;
    if amfi.get_developer_mode_status().await? {
        return Ok(());
    }
    AmfiClient::connect(provider).await?.reveal_developer_mode_option_in_ui().await?;
    Err(Trouble::Need(Need::DeveloperMode))
}

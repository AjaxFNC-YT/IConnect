pub mod controls;
pub mod image;
pub mod input;
pub mod stream;
pub mod usb;
pub mod wifi;

use idevice::{
    IdeviceError, RsdService, core_device::DisplayServiceClient, rsd::RsdHandshake, tcp::handle::AdapterHandle,
};

pub(crate) type Socket = Box<dyn idevice::ReadWrite>;

pub const OLDEST_IOS: u32 = 27;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone {
    pub udid: String,
    pub name: String,
    pub ios: String,
    pub wireless: bool,
    pub screen: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    PlugIn,
    PickComputer,
    TypeCode(String),
    UsbService,
    Unlock,
    Trust,
    TrustDeclined,
    DeveloperMode,
    NewerIos(String),
    EndCall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Tunnel,
    DownloadImage,
    InstallImage,
    Screen,
}

#[derive(Debug, thiserror::Error)]
pub enum Trouble {
    #[error("waiting for the phone: {0:?}")]
    Need(Need),
    #[error("{0:#}")]
    Failed(#[from] anyhow::Error),
}

impl From<IdeviceError> for Trouble {
    fn from(error: IdeviceError) -> Self {
        match error {
            IdeviceError::PasswordProtected | IdeviceError::DeviceLocked => Self::Need(Need::Unlock),
            IdeviceError::UserDeniedPairing => Self::Need(Need::TrustDeclined),
            IdeviceError::PairingDialogResponsePending => Self::Need(Need::Trust),
            IdeviceError::DeveloperModeNotEnabled => Self::Need(Need::DeveloperMode),
            other => {
                let text = other.to_string();
                if text.contains("9022") || text.contains("camera or microphone is in use") {
                    Self::Need(Need::EndCall)
                } else {
                    Self::Failed(anyhow::Error::new(other))
                }
            }
        }
    }
}

impl From<std::io::Error> for Trouble {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Need(Need),
    Step(Step),
}

pub type Report<'a> = &'a (dyn Fn(Progress) + Send + Sync);

pub struct Link {
    pub phone: Phone,
    pub adapter: AdapterHandle,
    pub services: RsdHandshake,
}

impl Link {
    async fn open(phone: Phone, mut adapter: AdapterHandle, rsd_port: u16) -> Result<Self, Trouble> {
        let services = RsdHandshake::new(adapter.connect(rsd_port).await?).await?;
        Ok(Self { phone, adapter, services })
    }

    async fn get_ready(&mut self, rsd_port: u16, report: Report<'_>) -> Result<(), Trouble> {
        if !self.can_mirror() {
            image::install(self, report).await?;
            self.services = RsdHandshake::new(self.adapter.connect(rsd_port).await?).await?;
            if !self.can_mirror() {
                return Err(anyhow::anyhow!("the iPhone didn't start its screen service").into());
            }
        }
        Ok(())
    }

    fn can_mirror(&self) -> bool {
        self.services.services.contains_key(&*DisplayServiceClient::<Socket>::rsd_service_name())
    }

    pub async fn service<T: RsdService>(&self) -> Result<T, IdeviceError> {
        T::connect_rsd(&mut self.adapter.clone(), &mut self.services.clone()).await
    }
}

pub async fn connect(computer_id: &str, report: Report<'_>) -> Result<Link, Trouble> {
    let over_usb = usb::connect(computer_id, report).await;
    if matches!(over_usb, Err(Trouble::Need(Need::PlugIn | Need::UsbService)))
        && let Some(link) = wifi::connect(computer_id, report).await?
    {
        return Ok(link);
    }
    over_usb
}

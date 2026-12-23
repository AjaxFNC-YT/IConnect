use anyhow::Result;
use idevice::core_device::{
    ConfigurationServiceClient, OrientationServiceClient, RotationDirection, UserInterfaceStyle,
};

use super::{Link, Socket};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Rotate { clockwise: bool },
    Dark(bool),
    TextSize(usize),
    Read,
}

pub const TEXT_SIZES: [&str; 7] =
    ["extraSmall", "small", "medium", "large", "extraLarge", "extraExtraLarge", "extraExtraExtraLarge"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Appearance {
    pub dark: Option<bool>,
    pub text_size: Option<usize>,
}

pub async fn read(link: &Link) -> Result<Appearance> {
    let mut phone: ConfigurationServiceClient<Socket> = link.service().await?;
    let dark = phone.get_user_interface_style().await.ok().map(|style| style == UserInterfaceStyle::Dark);
    let text_size = phone.get_device_text_size().await.ok();
    Ok(Appearance { dark, text_size: text_size.and_then(|size| TEXT_SIZES.iter().position(|s| *s == size)) })
}

pub async fn set_dark(link: &Link, dark: bool) -> Result<()> {
    let mut phone: ConfigurationServiceClient<Socket> = link.service().await?;
    let style = if dark { UserInterfaceStyle::Dark } else { UserInterfaceStyle::Light };
    Ok(phone.set_user_interface_style(style).await?)
}

pub async fn set_text_size(link: &Link, size: usize) -> Result<()> {
    let mut phone: ConfigurationServiceClient<Socket> = link.service().await?;
    Ok(phone.set_device_text_size(TEXT_SIZES[size.min(TEXT_SIZES.len() - 1)]).await?)
}

pub async fn rotate(link: &Link, clockwise: bool) -> Result<bool> {
    let mut phone: OrientationServiceClient<Socket> = link.service().await?;
    let state = phone.rotate(if clockwise { RotationDirection::Right } else { RotationDirection::Left }).await?;
    tracing::debug!("turned: {state:?}");
    Ok(state.locked)
}

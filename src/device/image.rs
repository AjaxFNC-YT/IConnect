use std::path::Path;

use anyhow::{Context, Result, anyhow, ensure};
use idevice::cryptexd::{self, Cryptex1Assets};

use super::{Link, Progress, Report, Step, Trouble};

const SOURCE: &str =
    "https://raw.githubusercontent.com/doronz88/DeveloperDiskImage/main/PersonalizedImages/Xcode_iOS_DDI_Cryptex";
const MANIFEST: &str = "BuildManifest.plist";
const FILES: [&str; 4] = ["Image.dmg", "Image.dmg.trustcache", "Image.dmg.cryptex_info", "Image.dmg.root_hash"];

pub async fn install(link: &mut Link, report: Report<'_>) -> Result<(), Trouble> {
    let folder = crate::config::data_dir().join("developer-image");
    let cached = load(&folder);
    let had_cache = cached.is_ok();
    let assets = match cached {
        Ok(assets) => assets,
        Err(_) => fetch(&folder, report).await?,
    };
    report(Progress::Step(Step::InstallImage));
    let Err(error) = cryptexd::install_ddi(&mut link.adapter, &mut link.services, &assets).await else {
        return Ok(());
    };
    match Trouble::from(error) {
        Trouble::Failed(error) if had_cache => {
            tracing::warn!("installing the saved developer image failed ({error:#}), trying a fresh one");
            let assets = fetch(&folder, report).await?;
            report(Progress::Step(Step::InstallImage));
            cryptexd::install_ddi(&mut link.adapter, &mut link.services, &assets).await?;
            Ok(())
        }
        other => Err(other),
    }
}

fn load(folder: &Path) -> Result<Cryptex1Assets> {
    let read = |name: &str| std::fs::read(folder.join(name)).with_context(|| format!("reading {name}"));
    let manifest: plist::Dictionary = plist::from_bytes(&read(MANIFEST)?)?;
    let identity = idevice::tss::select_cryptex_build_identity(&manifest)?.clone();
    let [image, trust, info, hash] = FILES;
    Ok(Cryptex1Assets::from_parts(read(image)?, read(trust)?, read(info)?, read(hash)?, identity))
}

async fn fetch(folder: &Path, report: Report<'_>) -> Result<Cryptex1Assets> {
    report(Progress::Step(Step::DownloadImage));
    std::fs::create_dir_all(folder)?;
    let mut downloads = tokio::task::JoinSet::new();
    for name in FILES.into_iter().chain([MANIFEST]) {
        downloads.spawn(async move {
            let response = idevice::http::get(format!("{SOURCE}/{name}"))
                .await
                .map_err(|e| anyhow!("downloading Apple's developer image: {e}"))?;
            ensure!(response.status == 200, "downloading {name}: the server answered {}", response.status);
            anyhow::Ok((name, response.body))
        });
    }
    let mut files = Vec::new();
    while let Some(download) = downloads.join_next().await {
        files.push(download??);
    }
    for (name, body) in files {
        std::fs::write(folder.join(name), body).with_context(|| format!("saving {name}"))?;
    }
    load(folder)
}

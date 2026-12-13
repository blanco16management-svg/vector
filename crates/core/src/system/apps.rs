//! Store apps that come with Windows and can be removed. Only apps on this list are ever shown or touched.
use anyhow::{Context, Result, bail};
use windows::{
    ApplicationModel::{Package, PackageSignatureKind},
    Management::Deployment::PackageManager,
    core::HSTRING,
};

#[derive(Clone, Debug, PartialEq)]
pub struct StoreApp {
    /// The package family name.
    pub id: String,
    pub name: String,
    /// Most people never use it.
    pub junk: bool,
}

/// (start of the package name, what people call it, most people never use it)
const KNOWN: [(&str, &str, bool); 36] = [
    ("Clipchamp.Clipchamp", "Clipchamp", true),
    ("Microsoft.BingNews", "News", true),
    ("Microsoft.BingWeather", "Weather", false),
    ("Microsoft.BingSearch", "Bing Search", true),
    ("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection", true),
    ("Microsoft.GetHelp", "Get Help", true),
    ("Microsoft.Getstarted", "Tips", true),
    ("Microsoft.People", "People", true),
    ("Microsoft.Todos", "Microsoft To Do", false),
    ("Microsoft.PowerAutomateDesktop", "Power Automate", true),
    ("Microsoft.MicrosoftOfficeHub", "Microsoft 365", true),
    ("Microsoft.Copilot", "Copilot", true),
    ("Microsoft.WindowsFeedbackHub", "Feedback Hub", true),
    ("MicrosoftCorporationII.QuickAssist", "Quick Assist", false),
    ("Microsoft.549981C3F5F10", "Cortana", true),
    ("MSTeams", "Microsoft Teams", false),
    ("MicrosoftTeams", "Microsoft Teams (classic)", true),
    ("Microsoft.OutlookForWindows", "Outlook", false),
    ("Microsoft.WindowsMaps", "Maps", true),
    ("Microsoft.MixedReality.Portal", "Mixed Reality Portal", true),
    ("Microsoft.ZuneVideo", "Movies & TV", true),
    ("Microsoft.YourPhone", "Phone Link", false),
    ("MicrosoftCorporationII.MicrosoftFamily", "Microsoft Family", false),
    ("Microsoft.Windows.DevHome", "Dev Home", true),
    ("Microsoft.Windows.Ai.Copilot.Provider", "Copilot provider", true),
    ("Microsoft.WindowsAlarms", "Clock", false),
    ("Microsoft.WindowsSoundRecorder", "Sound Recorder", false),
    ("Microsoft.Office.OneNote", "OneNote (old version)", false),
    ("Microsoft.SkypeApp", "Skype", true),
    ("Microsoft.MicrosoftJournal", "Journal", false),
    ("king.com.", "Candy Crush games", true),
    ("SpotifyAB.SpotifyMusic", "Spotify", false),
    ("Disney.", "Disney+", false),
    ("Facebook.", "Facebook", false),
    ("BytedancePte.Ltd.TikTok", "TikTok", false),
    ("AmazonVideo.PrimeVideo", "Prime Video", false),
];

/// The app on the list that a package belongs to. Parts of Windows itself never count.
fn known(p: &Package) -> Option<(StoreApp, HSTRING)> {
    if p.IsFramework().ok()? || p.SignatureKind().ok()? == PackageSignatureKind::System {
        return None;
    }
    let id = p.Id().ok()?;
    let (_, name, junk) = find(&id.Name().ok()?.to_string())?;
    Some((StoreApp { id: id.FamilyName().ok()?.to_string(), name: (*name).into(), junk: *junk }, id.FullName().ok()?))
}

fn find(package: &str) -> Option<&'static (&'static str, &'static str, bool)> {
    KNOWN.iter().find(|(start, ..)| package.get(..start.len()).is_some_and(|s| s.eq_ignore_ascii_case(start)))
}

fn installed(manager: &PackageManager) -> Result<Vec<(StoreApp, HSTRING)>> {
    let packages = manager.FindPackagesByUserSecurityId(&HSTRING::new()).context("Windows couldn't list your apps")?;
    Ok(packages.into_iter().filter_map(|p| known(&p)).collect())
}

pub fn list() -> Vec<StoreApp> {
    let mut list: Vec<StoreApp> = PackageManager::new().map_err(Into::into).and_then(|m| installed(&m)).unwrap_or_default().into_iter().map(|a| a.0).collect();
    list.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    list.dedup_by(|a, b| a.id == b.id);
    list
}

/// Removes an app from `list` for the signed-in user. It can be installed again from the Microsoft Store.
pub fn remove(id: &str) -> Result<()> {
    let manager = PackageManager::new()?;
    let packages: Vec<_> = installed(&manager)?.into_iter().filter(|(a, _)| a.id == id).collect();
    if packages.is_empty() {
        bail!("This app isn't installed any more");
    }
    for (_, full_name) in packages {
        let result = manager.RemovePackageAsync(&full_name)?.join()?;
        if result.ExtendedErrorCode()?.is_err() {
            bail!("{}", result.ErrorText()?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_packages() {
        assert_eq!(find("king.com.CandyCrushSaga").unwrap().1, "Candy Crush games");
        assert!(find("Microsoft.WindowsStore").is_none() && find("Microsoft.WindowsCalculator").is_none() && find("").is_none());
    }
}

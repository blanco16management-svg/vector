//! Switches Windows' own scheduled tasks on and off.
use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::VARIANT_BOOL,
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
            TaskScheduler::{IRegisteredTask, ITaskFolder, ITaskService, TaskScheduler},
            Variant::VARIANT,
        },
    },
    core::BSTR,
};

fn with<T>(work: impl FnOnce(&ITaskFolder) -> Result<T>) -> Result<T> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| {
            let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            let none = VARIANT::default();
            service.Connect(&none, &none, &none, &none)?;
            service.GetFolder(&BSTR::from("\\"))
        })()
        .context("Task Scheduler didn't answer")
        .and_then(|root| work(&root));
        if init {
            CoUninitialize();
        }
        result
    }
}

fn find(root: &ITaskFolder, path: &str) -> Option<IRegisteredTask> {
    unsafe { root.GetTask(&BSTR::from(path)) }.ok()
}

/// The ones that exist on this PC, each with whether it is switched on.
pub fn states(paths: &[&'static str]) -> Vec<(&'static str, bool)> {
    with(|root| Ok(paths.iter().filter_map(|p| Some((*p, unsafe { find(root, p)?.Enabled() }.ok()?.as_bool()))).collect())).unwrap_or_default()
}

/// Tasks that don't exist are skipped.
pub fn set<'a>(paths: impl IntoIterator<Item = &'a str>, on: bool) -> Result<()> {
    with(|root| {
        for path in paths {
            if let Some(task) = find(root, path) {
                unsafe { task.SetEnabled(VARIANT_BOOL::from(on)) }.with_context(|| format!("Windows didn't allow changing {}", path.rsplit('\\').next().unwrap_or(path)))?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tasks_and_skips_missing_ones() {
        assert!(states(&[r"\Microsoft\Windows\Nope\Nothing"]).is_empty());
        assert!(set([r"\Microsoft\Windows\Nope\Nothing"], false).is_ok());
    }
}

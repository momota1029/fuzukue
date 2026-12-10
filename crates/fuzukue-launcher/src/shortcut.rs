use std::path::Path;
use windows::{
    core::{Interface, Result, GUID, HSTRING},
    Win32::{
        Foundation::PROPERTYKEY,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
            StructuredStorage::PROPVARIANT, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        },
        UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink},
    },
};

const APP_ID: &str = include_str!("../AppUserModelID.txt").trim_ascii();
const APP_ID_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: This guard balances a successful initialization on this thread.
        unsafe { CoUninitialize() };
    }
}

pub fn write(path: &Path, executable: &Path) -> Result<()> {
    let target = HSTRING::from(executable.as_os_str());
    let output = HSTRING::from(path.as_os_str());
    // SAFETY: COM is initialized on this thread and all strings outlive the calls.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&target)?;
        link.SetIconLocation(&target, 0)?;
        link.SetDescription(&HSTRING::from("Open Fuzukue"))?;
        let store: IPropertyStore = link.cast()?;
        store.SetValue(&APP_ID_KEY, &PROPVARIANT::from(APP_ID))?;
        store.Commit()?;
        link.cast::<IPersistFile>()?.Save(&output, false)
    }
}

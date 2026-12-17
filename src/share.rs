//! The Windows share sheet for a saved image.
use std::{cell::RefCell, ffi::c_void, path::Path};
use windows::{
    ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager},
    Foundation::{Collections::IIterable, EventRegistrationToken, TypedEventHandler},
    Storage::{IStorageItem, StorageFile},
    Win32::{Foundation::HWND, UI::Shell::IDataTransferManagerInterop},
    core::{AgileReference, HSTRING, Interface, Result, factory},
};

thread_local! {
    // The previous request's handler, removed before adding the next.
    static LAST: RefCell<Option<(DataTransferManager, EventRegistrationToken)>> = const { RefCell::new(None) };
}

pub fn share(window: *mut c_void, path: &Path) -> Result<()> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.get()?;
    let file = AgileReference::new(&file)?; // the handler must be Send
    let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    let manager: DataTransferManager = unsafe { interop.GetForWindow(HWND(window))? };
    if let Some((old, token)) = LAST.take() {
        old.RemoveDataRequested(token)?;
    }
    let handler = TypedEventHandler::new(move |_, args: &Option<DataRequestedEventArgs>| {
        if let Some(args) = args {
            let data = args.Request()?.Data()?;
            data.Properties()?.SetTitle(&HSTRING::from("ScreenRust snip"))?;
            let items = IIterable::<IStorageItem>::try_from(vec![Some(file.resolve()?.cast()?)])?;
            data.SetStorageItemsReadOnly(&items)?;
        }
        Ok(())
    });
    let token = manager.DataRequested(&handler)?;
    LAST.set(Some((manager, token)));
    unsafe { interop.ShowShareUIForWindow(HWND(window)) }
}

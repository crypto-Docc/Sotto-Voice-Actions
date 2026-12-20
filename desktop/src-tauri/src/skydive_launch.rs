//! One explicit Windows activation request. The caller owns capture checks and the repeat lock.
#![cfg(windows)]

use windows::core::{HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    APPMODEL_ERROR_NO_APPLICATION, APPMODEL_ERROR_NO_PACKAGE, ERROR_FILE_NOT_FOUND,
    ERROR_NOT_FOUND, ERROR_PACKAGE_NOT_REGISTERED_FOR_USER, E_ACCESSDENIED,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, IShellItem,
    SHCreateItemFromParsingName, AO_NONE,
};

const SKYDIVE_AUMID: &str = "OpenAI.Codex_2p2nqsd0c76g0!Skydive";

/// Run on a blocking worker. Success means Windows accepted the request, never readiness.
pub(crate) fn open_once() -> Result<(), String> {
    // SAFETY: no apartment state crosses a thread or await point. Both S_OK and
    // S_FALSE require a matching CoUninitialize; a changed apartment fails closed.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| "skydive_com_unavailable")?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: this local guard exists only after successful initialization.
            unsafe { CoUninitialize() };
        }
    }
    let _apartment = Apartment;

    launch_checked(
        |path| {
            // SAFETY: the fixed AppsFolder path lives through the call. Resolve only;
            // never invoke the shell item or fall back to launching the host app.
            let path = HSTRING::from(path);
            let _: IShellItem = unsafe { SHCreateItemFromParsingName(&path, None) }
                .map_err(|error| error.code())?;
            Ok(())
        },
        |id| {
            // SAFETY: COM is initialized here. The manager and strings are local
            // to this worker and released before the apartment guard is dropped.
            let manager: IApplicationActivationManager = unsafe {
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
            }
            .map_err(|error| error.code())?;
            let id = HSTRING::from(id);
            unsafe { manager.ActivateApplication(&id, PCWSTR::null(), AO_NONE) }
                .map_err(|error| error.code())
        },
    )
}

fn launch_checked(
    resolve: impl FnOnce(&str) -> Result<(), HRESULT>,
    request: impl FnOnce(&str) -> Result<u32, HRESULT>,
) -> Result<(), String> {
    let path = format!(r"shell:AppsFolder\{SKYDIVE_AUMID}");
    resolve(&path).map_err(|hr| failure_code(hr, "skydive_registration_unverified"))?;
    // The returned process can be the host. Do not expose it or use it as capture evidence.
    request(SKYDIVE_AUMID)
        .map(|_| ())
        .map_err(|hr| failure_code(hr, "skydive_activation_failed").to_owned())
}

fn failure_code(hr: HRESULT, fallback: &'static str) -> &'static str {
    if hr == E_ACCESSDENIED {
        "skydive_access_denied"
    } else if [
        APPMODEL_ERROR_NO_APPLICATION,
        APPMODEL_ERROR_NO_PACKAGE,
        ERROR_PACKAGE_NOT_REGISTERED_FOR_USER,
        ERROR_FILE_NOT_FOUND,
        ERROR_NOT_FOUND,
    ]
    .iter()
    .any(|code| code.to_hresult() == hr)
    {
        "skydive_not_registered"
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_FAIL;

    #[test]
    fn resolves_and_requests_only_the_skydive_entry() {
        let mut calls = 0;
        let result = launch_checked(
            |path| {
                assert_eq!(path, r"shell:AppsFolder\OpenAI.Codex_2p2nqsd0c76g0!Skydive");
                Ok(())
            },
            |id| {
                assert_eq!(id, "OpenAI.Codex_2p2nqsd0c76g0!Skydive");
                calls += 1;
                Ok(1234)
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(calls, 1);
    }

    #[test]
    fn failed_lookup_never_requests_activation() {
        for (hr, code) in [
            (ERROR_NOT_FOUND.to_hresult(), "skydive_not_registered"),
            (E_ACCESSDENIED, "skydive_access_denied"),
            (E_FAIL, "skydive_registration_unverified"),
        ] {
            let result = launch_checked(|_| Err(hr), |_| panic!("unexpected activation"));
            assert_eq!(result.unwrap_err(), code);
        }
    }

    #[test]
    fn failed_request_is_not_retried_even_if_registration_changed() {
        for (hr, code) in [
            (
                APPMODEL_ERROR_NO_APPLICATION.to_hresult(),
                "skydive_not_registered",
            ),
            (E_ACCESSDENIED, "skydive_access_denied"),
            (E_FAIL, "skydive_activation_failed"),
        ] {
            let mut calls = 0;
            let result = launch_checked(
                |_| Ok(()),
                |_| {
                    calls += 1;
                    Err(hr)
                },
            );
            assert_eq!(result.unwrap_err(), code);
            assert_eq!(calls, 1);
        }
    }
}

//! Current-user DPAPI only. Do not enable CRYPTPROTECT_LOCAL_MACHINE.
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

pub fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

pub fn protect(bytes: &[u8], label: PCWSTR) -> Option<Vec<u8>> {
    transform(bytes, Some(label))
}

pub fn unprotect(bytes: &[u8]) -> Option<Vec<u8>> {
    transform(bytes, None)
}

fn transform(bytes: &[u8], label: Option<PCWSTR>) -> Option<Vec<u8>> {
    if bytes.is_empty() {
        return None;
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().ok()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if let Some(label) = label {
            CryptProtectData(
                &input,
                label,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .ok()?;
        if output.pbData.is_null() {
            return None;
        }
        let buf = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let data = buf.to_vec();
        wipe(buf);
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Some(data)
    }
}

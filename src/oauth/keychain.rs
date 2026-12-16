//! Generic-password items in the login keychain (Security.framework). DeskVM keeps OAuth tokens
//! and client secrets here and nowhere else on disk. Items are created by the DeskVM app, so
//! macOS lets the same signed app read them back; an ad-hoc build that changed may be asked once.

use std::ffi::c_void;

type CFTypeRef = *const c_void;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: CFTypeRef;
    static kSecClassGenericPassword: CFTypeRef;
    static kSecAttrService: CFTypeRef;
    static kSecAttrAccount: CFTypeRef;
    static kSecAttrLabel: CFTypeRef;
    static kSecValueData: CFTypeRef;
    static kSecReturnData: CFTypeRef;
    static kSecMatchLimit: CFTypeRef;
    static kSecMatchLimitOne: CFTypeRef;
    fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> i32;
    fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> i32;
    fn SecItemUpdate(query: CFTypeRef, attributes: CFTypeRef) -> i32;
    fn SecItemDelete(query: CFTypeRef) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: [u8; 0];
    static kCFTypeDictionaryValueCallBacks: [u8; 0];
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFStringCreateWithBytes(allocator: CFTypeRef, bytes: *const u8, len: isize, encoding: u32, external: u8) -> CFTypeRef;
    fn CFDataCreate(allocator: CFTypeRef, bytes: *const u8, len: isize) -> CFTypeRef;
    fn CFDataGetLength(data: CFTypeRef) -> isize;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
    fn CFRelease(cf: CFTypeRef);
}

const UTF8: u32 = 0x0800_0100;
const NOT_FOUND: i32 = -25300;
const DUPLICATE: i32 = -25299;

/// A Core Foundation object this code created (released on drop).
struct Owned(CFTypeRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn string(s: &str) -> Owned {
    Owned(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) })
}

fn data(b: &[u8]) -> Owned {
    Owned(unsafe { CFDataCreate(std::ptr::null(), b.as_ptr(), b.len() as isize) })
}

fn dictionary(pairs: &[(CFTypeRef, CFTypeRef)]) -> Owned {
    let keys: Vec<CFTypeRef> = pairs.iter().map(|p| p.0).collect();
    let values: Vec<CFTypeRef> = pairs.iter().map(|p| p.1).collect();
    Owned(unsafe {
        CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            pairs.len() as isize,
            (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
            (&raw const kCFTypeDictionaryValueCallBacks).cast(),
        )
    })
}

fn failed(what: &str, status: i32) -> String {
    match status {
        -128 => format!("{what}: cancelled in the Keychain prompt"),
        -25308 => format!("{what}: the Keychain is locked or needs you at the Mac"),
        _ => format!("{what}: Keychain error {status}"),
    }
}

/// The item's data, or None when there is no such item.
pub(crate) fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
    let (s, a) = (string(service), string(account));
    let query = unsafe {
        dictionary(&[
            (kSecClass, kSecClassGenericPassword),
            (kSecAttrService, s.0),
            (kSecAttrAccount, a.0),
            (kSecReturnData, kCFBooleanTrue),
            (kSecMatchLimit, kSecMatchLimitOne),
        ])
    };
    let mut out: CFTypeRef = std::ptr::null();
    let status = unsafe { SecItemCopyMatching(query.0, &mut out) };
    if status == NOT_FOUND {
        return Ok(None);
    }
    if status != 0 {
        return Err(failed("Reading from the Keychain", status));
    }
    let result = Owned(out);
    let bytes = unsafe {
        let len = CFDataGetLength(result.0);
        std::slice::from_raw_parts(CFDataGetBytePtr(result.0), len as usize).to_vec()
    };
    Ok(Some(bytes))
}

/// Create or replace the item.
pub(crate) fn set(service: &str, account: &str, label: &str, value: &[u8]) -> Result<(), String> {
    let (s, a, l, v) = (string(service), string(account), string(label), data(value));
    let query = unsafe { dictionary(&[(kSecClass, kSecClassGenericPassword), (kSecAttrService, s.0), (kSecAttrAccount, a.0)]) };
    let update = unsafe { dictionary(&[(kSecValueData, v.0), (kSecAttrLabel, l.0)]) };
    let status = unsafe { SecItemUpdate(query.0, update.0) };
    if status == 0 {
        return Ok(());
    }
    if status != NOT_FOUND {
        return Err(failed("Saving to the Keychain", status));
    }
    let add = unsafe {
        dictionary(&[
            (kSecClass, kSecClassGenericPassword),
            (kSecAttrService, s.0),
            (kSecAttrAccount, a.0),
            (kSecAttrLabel, l.0),
            (kSecValueData, v.0),
        ])
    };
    match unsafe { SecItemAdd(add.0, std::ptr::null_mut()) } {
        0 => Ok(()),
        DUPLICATE => Err("Saving to the Keychain: the item appeared at the same time; try again".into()),
        status => Err(failed("Saving to the Keychain", status)),
    }
}

/// Remove the item (no item is fine).
pub(crate) fn delete(service: &str, account: &str) -> Result<(), String> {
    let (s, a) = (string(service), string(account));
    let query = unsafe { dictionary(&[(kSecClass, kSecClassGenericPassword), (kSecAttrService, s.0), (kSecAttrAccount, a.0)]) };
    match unsafe { SecItemDelete(query.0) } {
        0 | NOT_FOUND => Ok(()),
        status => Err(failed("Removing from the Keychain", status)),
    }
}

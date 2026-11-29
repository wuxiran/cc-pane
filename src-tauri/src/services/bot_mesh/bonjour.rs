//! macOS：经系统 mDNSResponder（DNS-SD，`DNSServiceRegister`）广播 `_ccpanes._tcp`。
//!
//! 为什么不用 mdns-sd 自带的 responder：macOS「本地网络」隐私闸门会让进程自己往
//! 物理网卡发的多播（224.0.0.251）直接 `EHOSTUNREACH`（os error 65），只有 lo0
//! 发得出去——`dns-sd -L` 于是只看到 interface 1 / 127.0.0.1，局域网设备搜不到。
//! 交给 mDNSResponder 广播：所有活动网卡、各网卡的正确地址、网卡变化时由系统自动
//! 更新，主机名用本机默认 `.local` 名。注销 = 释放 `DNSServiceRef`。
//!
//! 符号在 libSystem（libsystem_dnssd）里，无需额外依赖。

/// DNS-SD 单个 label 上限（字节）。
#[cfg(any(target_os = "macos", test))]
const MAX_INSTANCE_NAME_BYTES: usize = 63;
/// TXT 单条 `key=value` 上限（字节，长度前缀是 u8）。
#[cfg(any(target_os = "macos", test))]
const MAX_TXT_ENTRY_BYTES: usize = 255;

/// TXT record 线格式：每条 `len(u8) + "key=value"`；键按字典序，超长条目丢弃。
#[cfg(any(target_os = "macos", test))]
pub(crate) fn encode_txt(entries: &std::collections::HashMap<String, String>) -> Vec<u8> {
    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort();
    let mut out = Vec::new();
    for key in keys {
        let entry = format!("{key}={}", entries[key]);
        if entry.len() > MAX_TXT_ENTRY_BYTES {
            continue;
        }
        out.push(entry.len() as u8);
        out.extend_from_slice(entry.as_bytes());
    }
    out
}

/// 实例名截到 63 字节以内（按字符边界）。
#[cfg(any(target_os = "macos", test))]
pub(crate) fn instance_name(raw: &str) -> String {
    let mut end = raw.len().min(MAX_INSTANCE_NAME_BYTES);
    while !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].to_string()
}

#[cfg(target_os = "macos")]
mod ffi {
    use std::ffi::{c_char, c_void};

    pub type DnsServiceRef = *mut c_void;

    extern "C" {
        /// `callBack` 允许传 NULL（dns_sd.h：不关心结果时）；冲突时系统自动改名。
        pub fn DNSServiceRegister(
            sd_ref: *mut DnsServiceRef,
            flags: u32,
            interface_index: u32,
            name: *const c_char,
            regtype: *const c_char,
            domain: *const c_char,
            host: *const c_char,
            port_network_order: u16,
            txt_len: u16,
            txt_record: *const c_void,
            callback: *const c_void,
            context: *mut c_void,
        ) -> i32;
        pub fn DNSServiceRefDeallocate(sd_ref: DnsServiceRef);
    }
}

/// 一次活着的 Bonjour 注册；drop 即注销。
#[cfg(target_os = "macos")]
pub struct Registration {
    sd_ref: ffi::DnsServiceRef,
}

// SAFETY: DNSServiceRef 只是指向客户端连接的不透明句柄；我们只在持有 MdnsHub 的
// Mutex 时创建/释放它，不存在并发访问。
#[cfg(target_os = "macos")]
unsafe impl Send for Registration {}

#[cfg(target_os = "macos")]
impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: sd_ref 来自成功的 DNSServiceRegister，且只释放这一次。
        unsafe { ffi::DNSServiceRefDeallocate(self.sd_ref) };
    }
}

/// 在所有网卡（interfaceIndex = 0）上注册；`regtype` 形如 `_ccpanes._tcp`。
#[cfg(target_os = "macos")]
pub fn register(
    name: &str,
    regtype: &str,
    port: u16,
    txt: &std::collections::HashMap<String, String>,
) -> Result<Registration, String> {
    use std::ffi::CString;

    let name = CString::new(instance_name(name)).map_err(|e| e.to_string())?;
    let regtype = CString::new(regtype).map_err(|e| e.to_string())?;
    let txt = encode_txt(txt);
    let txt_len = u16::try_from(txt.len()).map_err(|_| "TXT record too large".to_string())?;
    let mut sd_ref: ffi::DnsServiceRef = std::ptr::null_mut();
    // SAFETY: 所有指针在调用期间有效；host/domain 传 NULL = 本机默认主机名 + local.。
    let code = unsafe {
        ffi::DNSServiceRegister(
            &mut sd_ref,
            0,
            0,
            name.as_ptr(),
            regtype.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            port.to_be(),
            txt_len,
            txt.as_ptr().cast(),
            std::ptr::null(),
            std::ptr::null_mut(),
        )
    };
    if code != 0 || sd_ref.is_null() {
        return Err(format!("DNSServiceRegister failed: {code}"));
    }
    Ok(Registration { sd_ref })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn txt_is_length_prefixed_and_sorted() {
        let txt = HashMap::from([
            ("port".to_string(), "14200".to_string()),
            ("name".to_string(), "Mac".to_string()),
            ("big".to_string(), "x".repeat(300)),
        ]);
        let mut expected = vec![8u8];
        expected.extend_from_slice(b"name=Mac");
        expected.push(10);
        expected.extend_from_slice(b"port=14200");
        assert_eq!(encode_txt(&txt), expected);
    }

    #[test]
    fn instance_name_truncates_on_char_boundary() {
        assert_eq!(instance_name("Mac-abc123"), "Mac-abc123");
        let long = "吴".repeat(30); // 90 字节
        let cut = instance_name(&long);
        assert!(cut.len() <= 63);
        assert_eq!(cut, "吴".repeat(21));
    }
}

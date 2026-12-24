#![no_main]
//! What discovery reads from anyone nearby: the local network TXT record, the Bluetooth window information and
//! Bluetooth stream packets. They are read or refused cleanly, and an announcement writes back to itself.
use keep_ble::gatt::Packet;
use keep_sync::lan::announce::{from_txt, from_window_info, window_info_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((announcement, psm)) = from_window_info(data) {
        let again =
            from_window_info(&window_info_bytes(&announcement, psm)).expect("written info reads");
        assert_eq!(again, (announcement, psm));
    }
    let text = String::from_utf8_lossy(data);
    let txt: Vec<(String, String)> = text
        .split('\n')
        .map(|line| line.split_once('=').unwrap_or((line, "")))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    let _ = from_txt(&txt);
    if let Some(packet) = Packet::decode(data) {
        assert_eq!(Packet::decode(&packet.encode()), Some(packet));
    }
});

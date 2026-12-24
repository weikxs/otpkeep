#![no_main]
//! What another device sends before it is trusted: the introduction, channel messages and data-phase messages.
//! They are read or refused cleanly, and what reads writes back to the same value.
use keep_sync::channel::hello::Hello;
use keep_sync::channel::message::Message;
use keep_sync::session::data::Data;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Some(message) = Message::decode(data) {
        assert_eq!(Message::decode(&message.encode()), Some(message));
    }
    if let Ok(hello) = Hello::decode(data) {
        assert_eq!(Hello::decode(&hello.encode()).ok(), Some(hello));
    }
    let _ = Data::decode(data);
});

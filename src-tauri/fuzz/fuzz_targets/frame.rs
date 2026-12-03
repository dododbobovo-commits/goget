//! Arbitrary bytes from a peer must never panic the frame decoder.
#![no_main]
use goget_lib::proto::{Msg, read_frame};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    rt.block_on(async {
        let mut r = data;
        // Read frames until the input ends or is rejected.
        while let Ok(Some(_)) = read_frame::<_, Msg>(&mut r).await {}
    });
});

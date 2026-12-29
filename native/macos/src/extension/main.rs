//! The camera extension: the system runs it, in a sandbox, while a program uses "AirSub Camera" or airsub sends to it.
//!
//! It has one device with two streams. Programs watch the source. airsub fills the sink, and every picture goes from
//! there to the source as it is, or scaled if the watching program chose another size. Without airsub, the source shows a
//! plain dark picture. Nothing runs while nobody watches and airsub does not send.

#[cfg(target_os = "macos")]
#[path = "../../../../src/camera/macos/buffers.rs"]
mod buffers;
#[cfg(target_os = "macos")]
mod camera;
#[cfg(target_os = "macos")]
mod log;
#[cfg(target_os = "macos")]
mod objects;
#[path = "../../../../src/camera/macos/shared.rs"]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod shared;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod timing;

#[cfg(target_os = "macos")]
fn main() {
    use objc2_core_foundation::CFRunLoop;
    use objc2_core_media_io::CMIOExtensionProvider;

    let service = match objects::Service::new() {
        Ok(service) => service,
        Err(e) => {
            log::error(&format!("cannot start: {e}"));
            std::process::exit(1);
        }
    };
    // SAFETY: the provider and everything that it refers to stay in `service`.
    unsafe { CMIOExtensionProvider::startServiceWithProvider(service.provider()) };
    CFRunLoop::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("airsub-camera-extension: only for macOS");
    std::process::exit(1);
}

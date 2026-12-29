//! Requests to the SystemExtensions framework.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSApplication,
    NSApplicationActivationPolicy,
};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
use objc2_system_extensions::{
    OSSystemExtensionErrorDomain, OSSystemExtensionManager, OSSystemExtensionProperties,
    OSSystemExtensionReplacementAction, OSSystemExtensionRequest, OSSystemExtensionRequestDelegate,
    OSSystemExtensionRequestResult,
};

use crate::Action;
use crate::messages::{Installed, NEEDS_APPROVAL, explain, status};

/// The user needs time to find the switch in System Settings. Without an answer, the request stays there.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

enum Event {
    NeedsApproval,
    Done(OSSystemExtensionRequestResult),
    Found(String),
    Failed(String),
}

define_class!(
    // SAFETY: NSObject has no requirements for subclasses, and Delegate does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AirsubSetupDelegate"]
    #[ivars = RefCell<Vec<Event>>]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl OSSystemExtensionRequestDelegate for Delegate {
        #[unsafe(method(request:actionForReplacingExtension:withExtension:))]
        fn replaces(
            &self,
            _: &OSSystemExtensionRequest,
            _: &OSSystemExtensionProperties,
            _: &OSSystemExtensionProperties,
        ) -> OSSystemExtensionReplacementAction {
            // The user has just asked for the version in this app.
            OSSystemExtensionReplacementAction::Replace
        }

        #[unsafe(method(requestNeedsUserApproval:))]
        fn needs_approval(&self, _: &OSSystemExtensionRequest) {
            self.add(Event::NeedsApproval);
        }

        #[unsafe(method(request:didFinishWithResult:))]
        fn finished(&self, _: &OSSystemExtensionRequest, result: OSSystemExtensionRequestResult) {
            self.add(Event::Done(result));
        }

        #[unsafe(method(request:didFailWithError:))]
        fn failed(&self, _: &OSSystemExtensionRequest, error: &NSError) {
            self.add(Event::Failed(describe(error)));
        }

        #[unsafe(method(request:foundProperties:))]
        fn found(
            &self,
            _: &OSSystemExtensionRequest,
            properties: &NSArray<OSSystemExtensionProperties>,
        ) {
            self.add(Event::Found(summarize(properties)));
        }
    }
);

impl Delegate {
    fn new(main: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(RefCell::default());
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }

    fn add(&self, event: Event) {
        self.ivars().borrow_mut().push(event);
    }
}

fn describe(error: &NSError) -> String {
    // SAFETY: a constant of the system.
    let is_known = &*error.domain() == unsafe { OSSystemExtensionErrorDomain };
    let text = error.localizedDescription();
    match explain(error.code()).filter(|_| is_known) {
        Some(hint) => format!("{hint} (error {}: {text})", error.code()),
        None => format!("{text} ({} {})", error.domain(), error.code()),
    }
}

fn summarize(properties: &NSArray<OSSystemExtensionProperties>) -> String {
    // SAFETY: no requirements.
    let all: Vec<_> = properties
        .iter()
        .map(|p| unsafe {
            (
                p.bundleShortVersion().to_string(),
                p.isEnabled(),
                p.isAwaitingUserApproval(),
                p.isUninstalling(),
            )
        })
        .collect();
    let installed: Vec<_> = all
        .iter()
        .map(
            |(version, is_enabled, is_awaiting_approval, is_uninstalling)| Installed {
                version,
                is_enabled: *is_enabled,
                is_awaiting_approval: *is_awaiting_approval,
                is_uninstalling: *is_uninstalling,
            },
        )
        .collect();
    status(&installed)
}

/// Waits for the end of the request and returns what to tell the user. `progress` hears of what comes before.
pub fn run(action: Action, mut progress: impl FnMut(&str)) -> Result<String, String> {
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let app = NSBundle::mainBundle()
        .bundleIdentifier()
        .ok_or("this program only works inside of \"AirSub Camera.app\"")?;
    // The build script names the extension like this.
    let extension = NSString::from_str(&format!("{app}.extension"));
    let queue = DispatchQueue::main();
    // SAFETY: the main queue calls the delegate on the main thread, where it lives.
    let request = unsafe {
        match action {
            Action::Activate => {
                OSSystemExtensionRequest::activationRequestForExtension_queue(&extension, queue)
            }
            Action::Deactivate => {
                OSSystemExtensionRequest::deactivationRequestForExtension_queue(&extension, queue)
            }
            Action::Status => {
                OSSystemExtensionRequest::propertiesRequestForExtension_queue(&extension, queue)
            }
        }
    };
    let delegate = Delegate::new(main);
    // SAFETY: the request does not keep the delegate, but it is there until the end of this function.
    unsafe {
        request.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        OSSystemExtensionManager::sharedManager().submitRequest(&request);
    }

    let start = Instant::now();
    let result = loop {
        autoreleasepool(|_| {
            // SAFETY: a constant of the system.
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.25, true);
        });
        let events = delegate.ivars().take();
        let end = events.into_iter().find_map(|event| match event {
            Event::NeedsApproval => {
                progress(NEEDS_APPROVAL);
                None
            }
            Event::Done(result) => Some(finish(action, result)),
            Event::Found(status) => Some(Ok(status)),
            Event::Failed(e) => Some(Err(e)),
        });
        if let Some(end) = end {
            break end;
        }
        if start.elapsed() > PATIENCE {
            break Err(
                "no answer from macOS: is the approval in System Settings still open?".into(),
            );
        }
    };
    // SAFETY: as above.
    unsafe { request.setDelegate(None) };
    result
}

fn finish(action: Action, result: OSSystemExtensionRequestResult) -> Result<String, String> {
    let is_now = match result {
        OSSystemExtensionRequestResult::Completed => true,
        OSSystemExtensionRequestResult::WillCompleteAfterReboot => false,
        other => return Err(format!("unknown answer from macOS: {}", other.0)),
    };
    Ok(match (action, is_now) {
        // Asking for the properties ends with `Found`, which comes first.
        (Action::Status, _) => status(&[]),
        (Action::Activate, true) => {
            "\"AirSub Camera\" is active. Restart programs that are already open to see it there."
        }
        .into(),
        (Action::Activate, false) => {
            "\"AirSub Camera\" will be active after a restart of the Mac.".into()
        }
        (Action::Deactivate, true) => {
            "\"AirSub Camera\" is not active any more. You can delete the app now.".into()
        }
        (Action::Deactivate, false) => {
            "\"AirSub Camera\" will be gone after a restart of the Mac.".into()
        }
    })
}

/// For a double click in Finder.
pub fn ask() -> Result<(), String> {
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    #[allow(deprecated)] // The replacement needs macOS 14.
    app.activateIgnoringOtherApps(true);

    let choice = alert(
        main,
        "AirSub Camera",
        "The camera that airsub offers to OBS and video meetings. Activating it needs your approval in System \
         Settings. Deactivate it before you delete this app.",
        &["Activate", "Deactivate", "Cancel"],
    );
    let action = if choice == NSAlertFirstButtonReturn {
        Action::Activate
    } else if choice == NSAlertSecondButtonReturn {
        Action::Deactivate
    } else {
        return Ok(());
    };
    let result = run(action, |message| {
        alert(main, "One more step", message, &["OK"]);
    });
    match &result {
        Ok(message) => alert(main, "AirSub Camera", message, &["OK"]),
        Err(e) => alert(main, "That did not work", e, &["OK"]),
    };
    result.map(|_| ())
}

fn alert(main: MainThreadMarker, title: &str, text: &str, buttons: &[&str]) -> isize {
    let alert = NSAlert::new(main);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    for button in buttons {
        alert.addButtonWithTitle(&NSString::from_str(button));
    }
    alert.runModal()
}

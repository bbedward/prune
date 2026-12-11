//! The iOS audio session's interruptions (a call, an alarm, Siri) as [`OutputEvent`]s, so the
//! engine pauses with them and resumes when iOS says to. cpal stops and restarts its RemoteIO
//! unit itself; this keeps the engine's state (and the clock) in step.

use super::OutputEvent;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_avf_audio::{
    AVAudioSessionInterruptionNotification, AVAudioSessionInterruptionOptionKey, AVAudioSessionInterruptionOptions,
    AVAudioSessionInterruptionType, AVAudioSessionInterruptionTypeKey,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSNumber, NSString};
use parking_lot::Mutex;
use std::ptr::NonNull;
use std::sync::Arc;

pub(crate) struct Interruptions {
    observer: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

// SAFETY: NSNotificationCenter is thread-safe; the token is only used to remove the observer.
unsafe impl Send for Interruptions {}
unsafe impl Sync for Interruptions {}

fn number(n: &NSNotification, key: Option<&NSString>) -> Option<usize> {
    let value = n.userInfo()?.objectForKey(key?)?;
    Some(value.downcast::<NSNumber>().ok()?.unsignedIntegerValue())
}

impl Interruptions {
    pub(crate) fn observe(events: Arc<Mutex<Vec<OutputEvent>>>) -> Self {
        // SAFETY: an immutable framework constant.
        let Some(name) = (unsafe { AVAudioSessionInterruptionNotification }) else {
            return Self { observer: None };
        };
        let block = RcBlock::new(move |n: NonNull<NSNotification>| {
            // SAFETY: the notification is valid for the duration of the call.
            let n = unsafe { n.as_ref() };
            let Some(kind) = number(n, unsafe { AVAudioSessionInterruptionTypeKey }) else { return };
            let ev = if AVAudioSessionInterruptionType(kind) == AVAudioSessionInterruptionType::Began {
                OutputEvent::Interrupted
            } else {
                let options = number(n, unsafe { AVAudioSessionInterruptionOptionKey }).unwrap_or(0);
                let resume = AVAudioSessionInterruptionOptions(options)
                    .contains(AVAudioSessionInterruptionOptions::ShouldResume);
                OutputEvent::InterruptionEnded { resume }
            };
            events.lock().push(ev);
        });
        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: the block is 'static and thread-safe (it only locks `events`).
        let observer = unsafe { center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) };
        Self { observer: Some(observer) }
    }
}

impl Drop for Interruptions {
    fn drop(&mut self) {
        if let Some(o) = self.observer.take() {
            // SAFETY: `o` came from addObserverForName on the same center.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(o.as_ref()) };
        }
    }
}

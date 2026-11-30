//! Captures what the computer plays (the other people on a call), so a
//! meeting recorded with headphones still has both sides.
//!
//! macOS uses a Core Audio process tap (macOS 14.2+) rather than
//! ScreenCaptureKit: it asks only for "System Audio Recording" instead of
//! Screen Recording, needs no video stream, and its bindings
//! (`objc2-core-audio`) are already in the tree. The tap is a private,
//! global mono mixdown of every process but Heed, read through a private
//! aggregate device.
//!
//! The capture callback runs on Core Audio's real-time thread, so it only
//! copies samples into a lock-free ring; the sink thread drains it.

use anyhow::Result;

/// A running capture. Dropping it stops the capture.
pub struct SystemAudio {
    #[cfg(target_os = "macos")]
    inner: macos::Tap,
}

/// The receiving end of a capture: mono `f32` at `sample_rate`.
pub struct SystemFeed {
    pub sample_rate: u32,
    pub consumer: rtrb::Consumer<f32>,
}

impl SystemFeed {
    /// Moves everything captured so far into `out`.
    pub fn drain_into(&mut self, out: &mut Vec<f32>) {
        let available = self.consumer.slots();
        if let Ok(chunk) = self.consumer.read_chunk(available) {
            let (first, second) = chunk.as_slices();
            out.extend_from_slice(first);
            out.extend_from_slice(second);
            chunk.commit_all();
        }
    }
}

impl SystemAudio {
    /// Starts capturing system audio. Fails on macOS before 14.2, when Core
    /// Audio refuses the tap, and on every other platform.
    pub fn start() -> Result<(Self, SystemFeed)> {
        #[cfg(target_os = "macos")]
        {
            let (inner, feed) = macos::Tap::start()?;
            Ok((Self { inner }, feed))
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(anyhow::anyhow!(
                "System audio capture is only available on macOS"
            ))
        }
    }

    /// Samples the callback had to drop because the ring was full.
    pub fn dropped(&self) -> u64 {
        #[cfg(target_os = "macos")]
        {
            self.inner.dropped()
        }
        #[cfg(not(target_os = "macos"))]
        {
            0
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::SystemFeed;
    use anyhow::{anyhow, bail, Context, Result};
    use log::warn;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::AnyThread;
    use objc2_core_audio::{
        kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceIsStackedKey,
        kAudioAggregateDeviceNameKey, kAudioAggregateDeviceSubDeviceListKey,
        kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey,
        kAudioAggregateDeviceUIDKey, kAudioHardwarePropertyTranslatePIDToProcessObject,
        kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
        kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey, kAudioTapPropertyFormat,
        AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID,
        AudioDeviceStart, AudioDeviceStop, AudioHardwareCreateAggregateDevice,
        AudioHardwareDestroyAggregateDevice, AudioObjectGetPropertyData, AudioObjectID,
        AudioObjectPropertyAddress, AudioObjectPropertySelector, CATapDescription,
        CATapMuteBehavior,
    };
    use objc2_core_audio_types::{
        kAudioFormatFlagIsFloat, kAudioFormatLinearPCM, AudioBufferList,
        AudioStreamBasicDescription, AudioTimeStamp,
    };
    use objc2_core_foundation::CFDictionary;
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
    use std::ffi::{c_void, CStr};
    use std::mem::size_of;
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    type OSStatus = i32;
    type CreateTapFn =
        unsafe extern "C" fn(*const CATapDescription, *mut AudioObjectID) -> OSStatus;
    type DestroyTapFn = unsafe extern "C" fn(AudioObjectID) -> OSStatus;

    /// Two seconds of headroom if the sink thread stalls.
    const RING_SECONDS: usize = 2;

    /// What the real-time callback owns.
    struct CallbackState {
        producer: rtrb::Producer<f32>,
        dropped: Arc<AtomicU64>,
    }

    pub struct Tap {
        destroy_tap: DestroyTapFn,
        tap: Option<AudioObjectID>,
        aggregate: Option<AudioObjectID>,
        io_proc: AudioDeviceIOProcID,
        running: bool,
        /// Freed in `Drop`, only after the callback is destroyed.
        state: *mut CallbackState,
        dropped: Arc<AtomicU64>,
    }

    // SAFETY: `state` is only touched by the Core Audio callback while it is
    // registered, and freed in `Drop` after `AudioDeviceDestroyIOProcID`
    // returns, which waits for a running callback to finish.
    unsafe impl Send for Tap {}

    /// The tap functions are macOS 14.2+. Looking them up at run time keeps
    /// Heed launching on older systems, where a direct link would not.
    fn lookup<T>(name: &CStr) -> Option<T> {
        // SAFETY: `dlsym` with a valid C string; the caller supplies the
        // function type that matches Apple's declaration.
        let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        (!symbol.is_null()).then(|| unsafe { std::mem::transmute_copy::<*mut c_void, T>(&symbol) })
    }

    fn check(status: OSStatus, what: &str) -> Result<()> {
        if status == 0 {
            Ok(())
        } else {
            Err(anyhow!("{what} failed (OSStatus {status})"))
        }
    }

    fn address(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        }
    }

    /// Heed's own Core Audio process object, so its sounds stay out of the tap.
    fn own_process_object() -> Option<AudioObjectID> {
        let pid: libc::pid_t = std::process::id() as libc::pid_t;
        let mut object: AudioObjectID = 0;
        let mut size = size_of::<AudioObjectID>() as u32;
        let addr = address(kAudioHardwarePropertyTranslatePIDToProcessObject);
        // SAFETY: every pointer refers to a live local of the declared size.
        let status = unsafe {
            AudioObjectGetPropertyData(
                kAudioObjectSystemObject as AudioObjectID,
                NonNull::from(&addr),
                size_of::<libc::pid_t>() as u32,
                (&pid as *const libc::pid_t).cast(),
                NonNull::from(&mut size),
                NonNull::from(&mut object).cast(),
            )
        };
        (status == 0 && object != 0).then_some(object)
    }

    fn ns_key(key: &CStr) -> Result<Retained<NSString>> {
        Ok(NSString::from_str(key.to_str().context("Core Audio key")?))
    }

    fn tap_format(tap: AudioObjectID) -> Result<AudioStreamBasicDescription> {
        let mut format = AudioStreamBasicDescription {
            mSampleRate: 0.0,
            mFormatID: 0,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 0,
            mBytesPerFrame: 0,
            mChannelsPerFrame: 0,
            mBitsPerChannel: 0,
            mReserved: 0,
        };
        let mut size = size_of::<AudioStreamBasicDescription>() as u32;
        let addr = address(kAudioTapPropertyFormat);
        // SAFETY: `format` is a live local of the declared size.
        let status = unsafe {
            AudioObjectGetPropertyData(
                tap,
                NonNull::from(&addr),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::from(&mut format).cast(),
            )
        };
        check(status, "Reading the tap format")?;
        Ok(format)
    }

    /// Averages every channel of every buffer down to mono and queues it.
    unsafe extern "C-unwind" fn io_proc(
        _device: AudioObjectID,
        _now: NonNull<AudioTimeStamp>,
        input: NonNull<AudioBufferList>,
        _input_time: NonNull<AudioTimeStamp>,
        _output: NonNull<AudioBufferList>,
        _output_time: NonNull<AudioTimeStamp>,
        client: *mut c_void,
    ) -> OSStatus {
        // SAFETY: `client` is the `CallbackState` registered with this proc,
        // alive until the proc is destroyed. Core Audio never runs one proc
        // concurrently with itself.
        let state = unsafe { &mut *client.cast::<CallbackState>() };
        // SAFETY: Core Audio passes a valid list of `mNumberBuffers` buffers.
        let list = unsafe { input.as_ref() };
        let buffers = unsafe {
            std::slice::from_raw_parts(list.mBuffers.as_ptr(), list.mNumberBuffers as usize)
        };

        let channels: usize = buffers.iter().map(|b| b.mNumberChannels as usize).sum();
        if channels == 0 {
            return 0;
        }
        let frames = buffers
            .iter()
            .filter(|b| b.mNumberChannels > 0 && !b.mData.is_null())
            .map(|b| b.mDataByteSize as usize / size_of::<f32>() / b.mNumberChannels as usize)
            .min()
            .unwrap_or(0);
        let scale = 1.0 / channels as f32;

        let mut dropped = 0u64;
        for frame in 0..frames {
            let mut sum = 0.0f32;
            for buffer in buffers.iter().filter(|b| !b.mData.is_null()) {
                let stride = buffer.mNumberChannels as usize;
                // SAFETY: `frame < frames`, which fits every buffer's size.
                let data = unsafe {
                    std::slice::from_raw_parts(buffer.mData.cast::<f32>(), frames * stride)
                };
                sum += data[frame * stride..(frame + 1) * stride]
                    .iter()
                    .sum::<f32>();
            }
            if state.producer.push(sum * scale).is_err() {
                dropped += 1;
            }
        }
        if dropped > 0 {
            state.dropped.fetch_add(dropped, Ordering::Relaxed);
        }
        0
    }

    impl Tap {
        pub fn start() -> Result<(Self, SystemFeed)> {
            let create_tap: CreateTapFn = lookup(c"AudioHardwareCreateProcessTap")
                .ok_or_else(|| anyhow!("System audio capture needs macOS 14.2 or later"))?;
            let destroy_tap: DestroyTapFn = lookup(c"AudioHardwareDestroyProcessTap")
                .ok_or_else(|| anyhow!("System audio capture needs macOS 14.2 or later"))?;
            if AnyClass::get(c"CATapDescription").is_none() {
                bail!("System audio capture needs macOS 14.2 or later");
            }

            let dropped = Arc::new(AtomicU64::new(0));
            // Built up step by step; `Drop` undoes whatever finished.
            let mut tap = Self {
                destroy_tap,
                tap: None,
                aggregate: None,
                io_proc: None,
                running: false,
                state: std::ptr::null_mut(),
                dropped: dropped.clone(),
            };

            let excluded: Vec<Retained<NSNumber>> = own_process_object()
                .map(|object| vec![NSNumber::new_u32(object)])
                .unwrap_or_default();
            let excluded = NSArray::from_retained_slice(&excluded);
            // SAFETY: CATapDescription exists (checked above); the setters
            // take plain values.
            let description = unsafe {
                let description = CATapDescription::initMonoGlobalTapButExcludeProcesses(
                    CATapDescription::alloc(),
                    &excluded,
                );
                description.setName(&NSString::from_str("Heed meeting audio"));
                description.setPrivate(true);
                description.setMuteBehavior(CATapMuteBehavior::Unmuted);
                description
            };

            let mut tap_id: AudioObjectID = 0;
            // SAFETY: a valid description and a live out-pointer.
            check(
                unsafe { create_tap(&*description, &mut tap_id) },
                "Creating the system audio tap",
            )?;
            tap.tap = Some(tap_id);

            let format = tap_format(tap_id)?;
            if format.mFormatID != kAudioFormatLinearPCM
                || format.mFormatFlags & kAudioFormatFlagIsFloat == 0
                || format.mBitsPerChannel != 32
            {
                bail!("The system audio tap isn't 32-bit float PCM");
            }
            let sample_rate = format.mSampleRate.round() as u32;
            if sample_rate == 0 {
                bail!("The system audio tap reported no sample rate");
            }

            // SAFETY: `UUID` and `UUIDString` return owned objects.
            let tap_uid = unsafe { description.UUID().UUIDString() };
            let aggregate_uid = NSString::from_str(&format!("computer.heed.meeting-tap.{tap_uid}"));
            let sub_tap = NSDictionary::<NSString, AnyObject>::from_slices(
                &[
                    &*ns_key(kAudioSubTapUIDKey)?,
                    &*ns_key(kAudioSubTapDriftCompensationKey)?,
                ],
                &[&*tap_uid as &AnyObject, &*NSNumber::new_bool(true)],
            );
            let taps = NSArray::from_retained_slice(&[sub_tap]);
            let no_devices = NSArray::<AnyObject>::new();
            let name = NSString::from_str("Heed Meeting Audio");
            let yes = NSNumber::new_bool(true);
            let no = NSNumber::new_bool(false);
            let keys = [
                ns_key(kAudioAggregateDeviceNameKey)?,
                ns_key(kAudioAggregateDeviceUIDKey)?,
                ns_key(kAudioAggregateDeviceIsPrivateKey)?,
                ns_key(kAudioAggregateDeviceIsStackedKey)?,
                ns_key(kAudioAggregateDeviceTapAutoStartKey)?,
                ns_key(kAudioAggregateDeviceSubDeviceListKey)?,
                ns_key(kAudioAggregateDeviceTapListKey)?,
            ];
            let values: [&AnyObject; 7] =
                [&name, &aggregate_uid, &yes, &no, &yes, &no_devices, &taps];
            let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
            let config = NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &values);

            let mut aggregate_id: AudioObjectID = 0;
            // SAFETY: NSDictionary is toll-free bridged to CFDictionary.
            let status = unsafe {
                let cf = &*(Retained::as_ptr(&config) as *const CFDictionary);
                AudioHardwareCreateAggregateDevice(cf, NonNull::from(&mut aggregate_id))
            };
            check(status, "Creating the system audio device")?;
            tap.aggregate = Some(aggregate_id);

            let capacity = sample_rate as usize * RING_SECONDS;
            let (producer, consumer) = rtrb::RingBuffer::new(capacity);
            tap.state = Box::into_raw(Box::new(CallbackState { producer, dropped }));

            let mut proc_id: AudioDeviceIOProcID = None;
            // SAFETY: `io_proc` matches `AudioDeviceIOProc`; `state` outlives
            // the registration (see `Drop`).
            let status = unsafe {
                AudioDeviceCreateIOProcID(
                    aggregate_id,
                    Some(io_proc),
                    tap.state.cast(),
                    NonNull::from(&mut proc_id),
                )
            };
            check(status, "Registering the system audio callback")?;
            tap.io_proc = proc_id;

            // SAFETY: a device and proc created above.
            check(
                unsafe { AudioDeviceStart(aggregate_id, tap.io_proc) },
                "Starting system audio capture",
            )?;
            tap.running = true;

            Ok((
                tap,
                SystemFeed {
                    sample_rate,
                    consumer,
                },
            ))
        }

        pub fn dropped(&self) -> u64 {
            self.dropped.load(Ordering::Relaxed)
        }
    }

    impl Drop for Tap {
        fn drop(&mut self) {
            if let Some(aggregate) = self.aggregate {
                // SAFETY: each call undoes a matching successful one above.
                unsafe {
                    if self.running {
                        let status = AudioDeviceStop(aggregate, self.io_proc);
                        if status != 0 {
                            warn!("Stopping system audio capture failed (OSStatus {status})");
                        }
                    }
                    if self.io_proc.is_some() {
                        AudioDeviceDestroyIOProcID(aggregate, self.io_proc);
                    }
                    AudioHardwareDestroyAggregateDevice(aggregate);
                }
            }
            if let Some(tap) = self.tap {
                // SAFETY: a tap this struct created.
                unsafe { (self.destroy_tap)(tap) };
            }
            if !self.state.is_null() {
                // SAFETY: from `Box::into_raw`, and no callback can run now.
                drop(unsafe { Box::from_raw(self.state) });
            }
        }
    }
}

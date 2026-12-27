// SPDX-License-Identifier: Apache-2.0
//! The part of SIL Kit's C API (`silkit/capi/*.h`, SIL Kit 5) netsim calls,
//! found in the user's library at run time. SIL Kit never changes the binary
//! interface of what its headers export, but for its experimental functions,
//! which are not used here.

use std::ffi::{c_char, c_int, c_void, CStr, OsStr};
use std::path::Path;

use libloading::{Library, Symbol};

/// The library's name in the system's library folders.
pub const LIBRARY: &str = "libSilKit.so";
/// The major version whose API this is.
const MAJOR: u32 = 5;

pub const FLAG_REMOTE: u32 = 1 << 4;
pub const FLAG_EXTENDED: u32 = 1 << 9;
pub const FLAG_FD: u32 = 1 << 12;
pub const FLAG_XL: u32 = 1 << 15;
/// Only the Frames others sent.
pub const DIRECTION_RECEIVE: u8 = 2;

/// SK_ID_MAKE(Can, SilKit_CanFrame): 'S', 'K', service 1, data type 1, version 1.
const CAN_FRAME_VERSION: u64 = (83 << 56) | (75 << 48) | (1 << 40) | (1 << 32) | (1 << 24);
/// SK_ID_MAKE(Participant, SilKit_LifecycleConfiguration): service 7, data type 2, version 1.
const LIFECYCLE_VERSION: u64 = (83 << 56) | (75 << 48) | (7 << 40) | (2 << 32) | (1 << 24);
/// The state of a participant that was lost or reported an error, and of the
/// whole run when it needs such a one: nobody gets another step then.
pub const STATE_ERROR: i16 = 90;
/// The last state of a participant that ended in order.
pub const STATE_SHUTDOWN: i16 = 110;
/// A participant that starts and stops together with the others.
const COORDINATED: i8 = 10;

#[repr(C)]
pub struct StructHeader {
    version: u64,
    reserved: [u64; 3],
}

#[repr(C)]
pub struct ByteVector {
    pub data: *const u8,
    pub size: usize,
}

#[repr(C)]
pub struct CanFrame {
    header: StructHeader,
    pub id: u32,
    pub flags: u32,
    pub dlc: u16,
    sdt: u8,
    vcid: u8,
    af: u32,
    pub data: ByteVector,
}

impl CanFrame {
    /// A classic CAN frame; `data` must outlive it.
    pub fn classic(id: u32, extended: bool, data: &[u8]) -> CanFrame {
        CanFrame {
            header: StructHeader {
                version: CAN_FRAME_VERSION,
                reserved: [0; 3],
            },
            id,
            flags: if extended { FLAG_EXTENDED } else { 0 },
            dlc: data.len() as u16,
            sdt: 0,
            vcid: 0,
            af: 0,
            data: ByteVector {
                data: data.as_ptr(),
                size: data.len(),
            },
        }
    }
}

#[repr(C)]
pub struct CanFrameEvent {
    header: StructHeader,
    /// When it was sent, in virtual time; without it, when it arrived.
    pub timestamp: u64,
    pub frame: *const CanFrame,
    direction: u8,
    user_context: *mut c_void,
}

#[repr(C)]
pub struct ParticipantConnection {
    header: StructHeader,
    pub name: *const c_char,
}

#[repr(C)]
pub struct ParticipantStatus {
    header: StructHeader,
    name: *const c_char,
    pub state: i16,
    pub reason: *const c_char,
    // the times: not read
}

#[repr(C)]
struct LifecycleConfiguration {
    header: StructHeader,
    operation_mode: i8,
}

type Code = c_int;
pub type Handle = *mut c_void;
pub type FrameHandler = unsafe extern "C" fn(context: *mut c_void, controller: Handle, event: *const CanFrameEvent);
pub type ConnectionHandler = unsafe extern "C" fn(context: *mut c_void, monitor: Handle, who: *const ParticipantConnection);

pub type StatusHandler = unsafe extern "C" fn(context: *mut c_void, monitor: Handle, name: *const c_char, status: *const ParticipantStatus);
pub type SystemHandler = unsafe extern "C" fn(context: *mut c_void, monitor: Handle, state: i16);
pub type LifecycleHandler = unsafe extern "C" fn(context: *mut c_void, lifecycle: Handle);
pub type AbortHandler = unsafe extern "C" fn(context: *mut c_void, lifecycle: Handle, last_state: i16);
pub type StepHandler = unsafe extern "C" fn(context: *mut c_void, time_sync: Handle, now_ns: u64, duration_ns: u64);

/// What to call as other programs come and go, in a SIL Kit thread.
pub struct WatchHandlers {
    pub joined: ConnectionHandler,
    pub left: ConnectionHandler,
    /// One that starts and stops with others changes its state.
    pub status: StatusHandler,
    /// The state of all those that start together changes.
    pub system: SystemHandler,
}

/// What to call as the run goes on, in a SIL Kit thread.
pub struct ClockHandlers {
    pub step: StepHandler,
    /// The run stops: this program or another asked.
    pub stopping: LifecycleHandler,
    pub shut_down: LifecycleHandler,
    pub aborted: AbortHandler,
}

/// A participant's part in SIL Kit's virtual time.
#[derive(Clone, Copy)]
pub struct Clock {
    lifecycle: Handle,
    time_sync: Handle,
}

/// The functions, as the headers declare them.
struct Functions {
    last_error: unsafe extern "C" fn() -> *const c_char,
    config_from_string: unsafe extern "C" fn(*mut Handle, *const c_char) -> Code,
    config_destroy: unsafe extern "C" fn(Handle) -> Code,
    participant_create: unsafe extern "C" fn(*mut Handle, Handle, *const c_char, *const c_char) -> Code,
    participant_destroy: unsafe extern "C" fn(Handle) -> Code,
    can_create: unsafe extern "C" fn(*mut Handle, Handle, *const c_char, *const c_char) -> Code,
    can_start: unsafe extern "C" fn(Handle) -> Code,
    can_send: unsafe extern "C" fn(Handle, *const CanFrame, *mut c_void) -> Code,
    can_add_frame_handler: unsafe extern "C" fn(Handle, *mut c_void, FrameHandler, u8, *mut u64) -> Code,
    monitor_create: unsafe extern "C" fn(*mut Handle, Handle) -> Code,
    monitor_set_connected: unsafe extern "C" fn(Handle, *mut c_void, ConnectionHandler) -> Code,
    monitor_set_disconnected: unsafe extern "C" fn(Handle, *mut c_void, ConnectionHandler) -> Code,
    monitor_add_system: unsafe extern "C" fn(Handle, *mut c_void, SystemHandler, *mut u64) -> Code,
    monitor_add_status: unsafe extern "C" fn(Handle, *mut c_void, StatusHandler, *mut u64) -> Code,
    lifecycle_create: unsafe extern "C" fn(*mut Handle, Handle, *const LifecycleConfiguration) -> Code,
    lifecycle_set_stop: unsafe extern "C" fn(Handle, *mut c_void, LifecycleHandler) -> Code,
    lifecycle_set_shutdown: unsafe extern "C" fn(Handle, *mut c_void, LifecycleHandler) -> Code,
    lifecycle_set_abort: unsafe extern "C" fn(Handle, *mut c_void, AbortHandler) -> Code,
    lifecycle_start: unsafe extern "C" fn(Handle) -> Code,
    lifecycle_stop: unsafe extern "C" fn(Handle, *const c_char) -> Code,
    time_sync_create: unsafe extern "C" fn(*mut Handle, Handle) -> Code,
    time_sync_set_step: unsafe extern "C" fn(Handle, *mut c_void, StepHandler, u64) -> Code,
    time_sync_complete: unsafe extern "C" fn(Handle) -> Code,
}

/// SIL Kit's library, loaded. Its methods turn its return codes into errors;
/// those that take a handle are unsafe: the handle must be one it made, still alive.
pub struct Api {
    f: Functions,
    pub version: String,
}

impl Api {
    /// Loads `library`, or the system's `libSilKit.so`.
    pub fn load(library: Option<&Path>) -> Result<Api, String> {
        let file: &OsStr = library.map_or(OsStr::new(LIBRARY), Path::as_os_str);
        let shown = file.to_string_lossy();
        // SAFETY: loading a library runs its initializers: the user chose it.
        let lib = unsafe { Library::new(file) }.map_err(|e| {
            // dlerror's text, not only "dlopen failed"
            let cause = std::error::Error::source(&e).map_or(e.to_string(), |s| s.to_string());
            format!("cannot load the SIL Kit library: {cause} (install SIL Kit {MAJOR}, and give its {LIBRARY} with --silkit-library)")
        })?;
        // Never unloaded: SIL Kit's threads and static data would outlive its code.
        let lib: &'static Library = Box::leak(Box::new(lib));

        fn find<T: Copy>(lib: &'static Library, shown: &str, name: &str) -> Result<T, String> {
            // SAFETY: T is the type the headers declare for `name` (Functions).
            let symbol: Result<Symbol<T>, _> = unsafe { lib.get(name) };
            symbol
                .map(|s| *s)
                .map_err(|_| format!("{shown} is not a SIL Kit {MAJOR} library: it has no {name}"))
        }
        macro_rules! find {
            ($name:literal) => {
                find(lib, &shown, $name)?
            };
        }

        // The version first: an older library may lack one of the functions.
        let major: unsafe extern "C" fn(*mut u32) -> Code = find!("SilKit_Version_Major");
        let text: unsafe extern "C" fn(*mut *const c_char) -> Code = find!("SilKit_Version_String");
        let (mut number, mut string) = (0u32, std::ptr::null());
        // SAFETY: both only write through the pointer they are given.
        let version = unsafe {
            if major(&mut number) != 0 || text(&mut string) != 0 {
                return Err(format!("{shown} does not say its version"));
            }
            c_string(string)
        };
        if number != MAJOR {
            return Err(format!("{shown} is SIL Kit {version}: netsim needs SIL Kit {MAJOR}"));
        }
        let f = Functions {
            last_error: find!("SilKit_GetLastErrorString"),
            config_from_string: find!("SilKit_ParticipantConfiguration_FromString"),
            config_destroy: find!("SilKit_ParticipantConfiguration_Destroy"),
            participant_create: find!("SilKit_Participant_Create"),
            participant_destroy: find!("SilKit_Participant_Destroy"),
            can_create: find!("SilKit_CanController_Create"),
            can_start: find!("SilKit_CanController_Start"),
            can_send: find!("SilKit_CanController_SendFrame"),
            can_add_frame_handler: find!("SilKit_CanController_AddFrameHandler"),
            monitor_create: find!("SilKit_SystemMonitor_Create"),
            monitor_set_connected: find!("SilKit_SystemMonitor_SetParticipantConnectedHandler"),
            monitor_set_disconnected: find!("SilKit_SystemMonitor_SetParticipantDisconnectedHandler"),
            monitor_add_system: find!("SilKit_SystemMonitor_AddSystemStateHandler"),
            monitor_add_status: find!("SilKit_SystemMonitor_AddParticipantStatusHandler"),
            lifecycle_create: find!("SilKit_LifecycleService_Create"),
            lifecycle_set_stop: find!("SilKit_LifecycleService_SetStopHandler"),
            lifecycle_set_shutdown: find!("SilKit_LifecycleService_SetShutdownHandler"),
            lifecycle_set_abort: find!("SilKit_LifecycleService_SetAbortHandler"),
            lifecycle_start: find!("SilKit_LifecycleService_StartLifecycle"),
            lifecycle_stop: find!("SilKit_LifecycleService_Stop"),
            time_sync_create: find!("SilKit_TimeSyncService_Create"),
            // the step ends when `complete` is called, not when the handler returns
            time_sync_set_step: find!("SilKit_TimeSyncService_SetSimulationStepHandlerAsync"),
            time_sync_complete: find!("SilKit_TimeSyncService_CompleteSimulationStep"),
        };
        Ok(Api { f, version })
    }

    fn done(&self, code: Code) -> Result<(), String> {
        if code == 0 {
            return Ok(());
        }
        // SAFETY: a string of the calling thread, valid until its next call.
        let text = unsafe { c_string((self.f.last_error)()) };
        Err(if text.is_empty() { format!("SIL Kit error {code}") } else { text })
    }

    /// A participant (SIL Kit's word for a program on its buses), connected to
    /// the registry. It logs nothing: its default log goes to stdout, where
    /// netsim prints the Trace. Its steps keep their size: SIL Kit otherwise
    /// shortens them when a tool asks for steps of changing sizes. A version that
    /// does not know this setting ignores it.
    pub fn participant(&self, name: &CStr, registry: &CStr) -> Result<Handle, String> {
        let settings = c"{\"Logging\": {\"Sinks\": []}, \"Experimental\": {\"TimeSynchronization\": {\"DynamicSimulationStep\": false}}}";
        let (mut config, mut participant) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: the strings live through the calls, which copy them; the
        // configuration is destroyed once, after its only use.
        unsafe {
            self.done((self.f.config_from_string)(&mut config, settings.as_ptr()))?;
            let made = self.done((self.f.participant_create)(
                &mut participant,
                config,
                name.as_ptr(),
                registry.as_ptr(),
            ));
            (self.f.config_destroy)(config);
            made?;
        }
        Ok(participant)
    }

    /// # Safety
    /// `participant` is alive; it and what it made are not used again.
    pub unsafe fn destroy(&self, participant: Handle) -> Result<(), String> {
        self.done((self.f.participant_destroy)(participant))
    }

    /// Calls the handlers as other programs come and go.
    ///
    /// # Safety
    /// `participant` is alive, and `context` stays valid until it is destroyed.
    pub unsafe fn watch(&self, participant: Handle, context: *mut c_void, handlers: &WatchHandlers) -> Result<(), String> {
        let (mut monitor, mut id) = (std::ptr::null_mut(), 0u64);
        self.done((self.f.monitor_create)(&mut monitor, participant))?;
        self.done((self.f.monitor_set_connected)(monitor, context, handlers.joined))?;
        self.done((self.f.monitor_set_disconnected)(monitor, context, handlers.left))?;
        self.done((self.f.monitor_add_status)(monitor, context, handlers.status, &mut id))?;
        self.done((self.f.monitor_add_system)(monitor, context, handlers.system, &mut id))
    }

    /// Takes part in virtual time, in steps of `step_ns`, and starts and stops
    /// together with the others. Nothing happens before `start`.
    ///
    /// # Safety
    /// `participant` is alive, and `context` stays valid until it is destroyed.
    pub unsafe fn clock(&self, participant: Handle, step_ns: u64, context: *mut c_void, handlers: &ClockHandlers) -> Result<Clock, String> {
        let configuration = LifecycleConfiguration {
            header: StructHeader {
                version: LIFECYCLE_VERSION,
                reserved: [0; 3],
            },
            operation_mode: COORDINATED,
        };
        let (mut lifecycle, mut time_sync) = (std::ptr::null_mut(), std::ptr::null_mut());
        self.done((self.f.lifecycle_create)(&mut lifecycle, participant, &configuration))?;
        self.done((self.f.lifecycle_set_stop)(lifecycle, context, handlers.stopping))?;
        self.done((self.f.lifecycle_set_shutdown)(lifecycle, context, handlers.shut_down))?;
        self.done((self.f.lifecycle_set_abort)(lifecycle, context, handlers.aborted))?;
        self.done((self.f.time_sync_create)(&mut time_sync, lifecycle))?;
        self.done((self.f.time_sync_set_step)(time_sync, context, handlers.step, step_ns))?;
        Ok(Clock { lifecycle, time_sync })
    }

    /// # Safety
    /// `clock` is of a participant still alive; so for the next two.
    pub unsafe fn start(&self, clock: Clock) -> Result<(), String> {
        self.done((self.f.lifecycle_start)(clock.lifecycle))
    }

    /// Ends the step whose handler was called.
    ///
    /// # Safety
    /// As `start`.
    pub unsafe fn complete_step(&self, clock: Clock) -> Result<(), String> {
        self.done((self.f.time_sync_complete)(clock.time_sync))
    }

    /// Stops the run, for all that take part. An error when it does not run.
    ///
    /// # Safety
    /// As `start`.
    pub unsafe fn stop(&self, clock: Clock, reason: &CStr) -> Result<(), String> {
        self.done((self.f.lifecycle_stop)(clock.lifecycle, reason.as_ptr()))
    }

    /// Joins a CAN bus: `received` is called for each Frame others send on it.
    ///
    /// # Safety
    /// `participant` is alive, and `context` stays valid until it is destroyed.
    pub unsafe fn join(
        &self,
        participant: Handle,
        controller: &CStr,
        network: &CStr,
        context: *mut c_void,
        received: FrameHandler,
    ) -> Result<Handle, String> {
        let (mut can, mut id) = (std::ptr::null_mut(), 0u64);
        self.done((self.f.can_create)(&mut can, participant, controller.as_ptr(), network.as_ptr()))?;
        self.done((self.f.can_add_frame_handler)(can, context, received, DIRECTION_RECEIVE, &mut id))?;
        self.done((self.f.can_start)(can))?;
        Ok(can)
    }

    /// # Safety
    /// `controller` is one `join` gave, of a participant still alive.
    pub unsafe fn send(&self, controller: Handle, frame: &CanFrame) -> Result<(), String> {
        self.done((self.f.can_send)(controller, frame, std::ptr::null_mut()))
    }
}

/// # Safety
/// `s` is null or a C string.
pub unsafe fn c_string(s: *const c_char) -> String {
    if s.is_null() {
        return String::new();
    }
    CStr::from_ptr(s).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// The layouts of the headers (64-bit, `#pragma pack(8)`).
    #[test]
    fn structs_are_laid_out_as_in_the_headers() {
        assert_eq!((size_of::<StructHeader>(), size_of::<CanFrame>()), (32, 64));
        assert_eq!(
            (offset_of!(CanFrame, id), offset_of!(CanFrame, dlc), offset_of!(CanFrame, data)),
            (32, 40, 48)
        );
        assert_eq!(offset_of!(CanFrameEvent, timestamp), 32);
        assert_eq!(
            (
                offset_of!(LifecycleConfiguration, operation_mode),
                size_of::<LifecycleConfiguration>()
            ),
            (32, 40)
        );
        assert_eq!(
            (offset_of!(ParticipantStatus, state), offset_of!(ParticipantStatus, reason)),
            (40, 48)
        );
        assert_eq!(LIFECYCLE_VERSION, 0x534b_0702_0100_0000);
        assert_eq!((offset_of!(CanFrameEvent, frame), size_of::<CanFrameEvent>()), (40, 64));
        assert_eq!(offset_of!(ParticipantConnection, name), 32);
    }
}

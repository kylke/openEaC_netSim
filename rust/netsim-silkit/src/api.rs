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
    timestamp: u64,
    pub frame: *const CanFrame,
    direction: u8,
    user_context: *mut c_void,
}

#[repr(C)]
pub struct ParticipantConnection {
    header: StructHeader,
    pub name: *const c_char,
}

type Code = c_int;
type Handle = *mut c_void;
pub type FrameHandler = unsafe extern "C" fn(context: *mut c_void, controller: Handle, event: *const CanFrameEvent);
pub type ConnectionHandler = unsafe extern "C" fn(context: *mut c_void, monitor: Handle, who: *const ParticipantConnection);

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
    /// netsim prints the Trace.
    pub fn participant(&self, name: &CStr, registry: &CStr) -> Result<Handle, String> {
        let quiet = c"{\"Logging\": {\"Sinks\": []}}";
        let (mut config, mut participant) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: the strings live through the calls, which copy them; the
        // configuration is destroyed once, after its only use.
        unsafe {
            self.done((self.f.config_from_string)(&mut config, quiet.as_ptr()))?;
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

    /// Calls the handlers when another program joins or leaves.
    ///
    /// # Safety
    /// `participant` is alive, and `context` stays valid until it is destroyed.
    pub unsafe fn watch(
        &self,
        participant: Handle,
        context: *mut c_void,
        joined: ConnectionHandler,
        left: ConnectionHandler,
    ) -> Result<(), String> {
        let mut monitor = std::ptr::null_mut();
        self.done((self.f.monitor_create)(&mut monitor, participant))?;
        self.done((self.f.monitor_set_connected)(monitor, context, joined))?;
        self.done((self.f.monitor_set_disconnected)(monitor, context, left))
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
        assert_eq!((offset_of!(CanFrameEvent, frame), size_of::<CanFrameEvent>()), (40, 64));
        assert_eq!(offset_of!(ParticipantConnection, name), 32);
    }
}

//! Resource readings. A value the system does not provide is null, never a guess.
use std::sync::Mutex;

use serde::Serialize;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::error::{Code, Result, err};

#[derive(Debug, Serialize)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory: u64,
    /// True only for processes OpenPeak started.
    pub managed: bool,
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub cpu_percent: f32,
    pub cores: usize,
    pub memory_total: u64,
    pub memory_used: u64,
    pub memory_available: u64,
    /// normal, warning or critical, as reported by macOS.
    pub pressure: Option<&'static str>,
    pub openpeak_memory: Option<u64>,
    pub agents: Vec<Process>,
}

const AGENTS: &[&str] = &[
    "claude",
    "codex",
    "gemini",
    "opencode",
    "cursor-agent",
    "copilot",
    "llama-server",
    "ollama",
];

pub struct Monitor(Mutex<System>);

impl Monitor {
    pub fn new() -> Result<Self> {
        match System::new() {
            Ok(s) => Ok(Monitor(Mutex::new(s))),
            Err(_) => err(Code::UnsupportedCapability, "This system does not report resource use"),
        }
    }

    /// Memory of this computer, in bytes.
    pub fn memory(&self) -> u64 {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.refresh_memory();
        s.total_memory()
    }

    /// CPU values cover the time since the previous call; the first call reports zero.
    pub fn snapshot(&self) -> Snapshot {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.refresh_memory();
        s.refresh_cpu_usage();
        s.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_exe(UpdateKind::OnlyIfNotSet),
        );
        let me = sysinfo::Pid::from_u32(std::process::id());
        // A model runs below a shell that ends it when the service is gone.
        let ours = |p: &sysinfo::Process| {
            let up = |id: Option<sysinfo::Pid>| id.and_then(|id| s.process(id)).and_then(|p| p.parent());
            p.parent() == Some(me) || up(p.parent()) == Some(me)
        };
        let mut agents: Vec<Process> = s
            .processes()
            .values()
            .filter_map(|p| {
                let name = p.name().to_str()?.to_lowercase();
                AGENTS.contains(&name.as_str()).then(|| Process {
                    pid: p.pid().as_u32(),
                    cpu_percent: p.cpu_usage(),
                    memory: p.memory(),
                    managed: ours(p),
                    name,
                })
            })
            .collect();
        agents.sort_by_key(|p| std::cmp::Reverse(p.memory));
        Snapshot {
            cpu_percent: s.global_cpu_usage(),
            cores: s.cpus().len(),
            memory_total: s.total_memory(),
            memory_used: s.used_memory(),
            memory_available: s.available_memory(),
            pressure: pressure(),
            openpeak_memory: s.process(me).map(|p| p.memory()),
            agents,
        }
    }
}

/// Memory a new program could use without pushing others out.
pub fn available() -> u64 {
    let Ok(mut s) = System::new() else { return 0 };
    s.refresh_memory();
    s.available_memory()
}

/// True only when macOS says the computer runs on its battery.
pub fn on_battery() -> bool {
    std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("'Battery Power'"))
}

#[cfg(target_os = "macos")]
pub fn pressure() -> Option<&'static str> {
    let (mut level, mut size) = (0i32, size_of::<i32>());
    // SAFETY: the name is NUL-terminated, and `size` matches the buffer it describes.
    let ok = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&raw mut level).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    match (ok, level) {
        (0, 1) => Some("normal"),
        (0, 2) => Some("warning"),
        (0, 4) => Some("critical"),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn pressure() -> Option<&'static str> {
    None
}

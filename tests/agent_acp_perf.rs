#![cfg(feature = "agent-fixture")]

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use kite_core::agent::{
    AgentEnvironmentVariable, AgentSession, AgentSessionConfig, AgentSessionEvent,
    AgentSessionEventCallback, AgentSessionEventSubscription, AgentSessionState, AgentStopReason,
    PermissionPolicy,
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

const LONG_CHUNK_BYTES: usize = 1024;
const LONG_CHUNKS: usize = 256;

struct Probe {
    sender: SyncSender<AgentSessionEvent>,
}

impl AgentSessionEventCallback for Probe {
    fn on_event(&self, event: AgentSessionEvent) {
        let _ = self.sender.send(event);
    }
}

#[derive(Debug)]
struct Sample {
    startup_ms: f64,
    prompt_bytes: u64,
    prompt_elapsed_ms: f64,
    prompt_output_ms: f64,
    long_output_bytes: u64,
    long_output_elapsed_ms: f64,
    long_output_throughput_mib_s: f64,
    transcript_append_ms: f64,
    peak_agent_memory_bytes: u64,
}

#[test]
#[ignore = "manual focused ACP runtime measurement; run in release mode"]
fn acp_runtime_long_output_latency() {
    const RUNS: usize = 10;
    let mut samples = (0..RUNS)
        .map(|_| run_sample().expect("ACP performance sample"))
        .collect::<Vec<_>>();

    for sample in &samples {
        eprintln!("{sample:?}");
    }

    samples.sort_by(|a, b| {
        a.long_output_elapsed_ms
            .total_cmp(&b.long_output_elapsed_ms)
    });
    let p50 = samples[samples.len() / 2].long_output_elapsed_ms;
    let p95 = samples[(samples.len() - 1).max(0)].long_output_elapsed_ms;
    eprintln!("LONG_ELAPSED_P50_MS={p50:.3}");
    eprintln!("LONG_ELAPSED_P95_MS={p95:.3}");
    eprintln!(
        "LONG_THROUGHPUT_MIB_S_LATEST={:.3}",
        samples.last().unwrap().long_output_throughput_mib_s
    );
}

fn run_sample() -> Result<Sample, String> {
    let config = AgentSessionConfig {
        program: env!("CARGO_BIN_EXE_kite-agent-fixture").to_string(),
        args: vec!["--scenario".to_string(), "long".to_string()],
        working_directory: env!("CARGO_MANIFEST_DIR").to_string(),
        environment: vec![AgentEnvironmentVariable {
            name: "FIXTURE_TOKEN".to_string(),
            value: "fixture-super-secret-token".to_string(),
        }],
        startup_timeout_ms: 5_000,
        turn_timeout_ms: 10_000,
        idle_timeout_ms: 5_000,
        shutdown_timeout_ms: 800,
        max_frame_bytes: 8 * 1024,
        max_output_bytes: 16 * 1024 * 1024,
        permission_policy: PermissionPolicy::AgentManaged,
        ..AgentSessionConfig::default()
    };

    let startup_started = Instant::now();
    let session = AgentSession::new(config).map_err(|error| format!("{error:?}"))?;
    let (sender, receiver) = mpsc::sync_channel(256);
    let subscription: Arc<AgentSessionEventSubscription> =
        session.subscribe(Box::new(Probe { sender }));
    session.start().map_err(|error| format!("{error:?}"))?;

    let (pid, startup_ms) = wait_for_ready(&receiver, startup_started)?;
    let mut memory = MemoryProbe::new(pid);

    let prompt_started = Instant::now();
    let prompt_done = Instant::now();
    session
        .send_prompt("measure".to_string(), Vec::new())
        .map_err(|error| format!("{error:?}"))?;
    let (prompt_bytes, prompt_elapsed, prompt_output_elapsed, _) = collect_turn(
        &receiver,
        &mut memory,
        prompt_started,
        LongOutputMode::Disabled,
    )?;
    let prompt_output_ms = prompt_output_elapsed.as_secs_f64() * 1_000.0;

    let long_started = Instant::now();
    session
        .send_prompt("measure long output".to_string(), Vec::new())
        .map_err(|error| format!("{error:?}"))?;
    let (long_bytes, long_elapsed, long_output_elapsed, append_elapsed) = collect_turn(
        &receiver,
        &mut memory,
        long_started,
        LongOutputMode::Enabled,
    )?;

    memory.refresh();
    let _ = prompt_done;
    session.shutdown();
    drop(subscription);

    Ok(Sample {
        startup_ms: startup_ms.as_secs_f64() * 1_000.0,
        prompt_bytes,
        prompt_elapsed_ms: prompt_elapsed.as_secs_f64() * 1_000.0,
        prompt_output_ms,
        long_output_bytes: long_bytes,
        long_output_elapsed_ms: long_output_elapsed.as_secs_f64() * 1_000.0,
        long_output_throughput_mib_s: long_bytes as f64
            / 1024.0
            / 1024.0
            / long_output_elapsed.as_secs_f64().max(0.000_001),
        transcript_append_ms: append_elapsed.as_secs_f64() * 1_000.0,
        peak_agent_memory_bytes: memory.peak,
    })
}

#[derive(Clone, Copy)]
enum LongOutputMode {
    Disabled,
    Enabled,
}

fn wait_for_ready(
    receiver: &mpsc::Receiver<AgentSessionEvent>,
    started: Instant,
) -> Result<(u32, Duration), String> {
    let deadline = started + Duration::from_secs(6);
    let mut pid = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("ACP startup timed out".to_string());
        }
        match receiver.recv_timeout(remaining) {
            Ok(AgentSessionEvent::ProcessStarted { pid: process_pid }) => pid = Some(process_pid),
            Ok(AgentSessionEvent::StateChanged {
                state: AgentSessionState::Ready,
            }) => {
                return pid
                    .map(|pid| (pid, started.elapsed()))
                    .ok_or_else(|| "ACP became ready before process start".to_string());
            }
            Ok(AgentSessionEvent::Error { failure }) => {
                return Err(format!("ACP startup failed: {failure:?}"));
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                return Err("ACP event channel closed during startup".to_string());
            }
        }
    }
}

fn collect_turn(
    receiver: &mpsc::Receiver<AgentSessionEvent>,
    memory: &mut MemoryProbe,
    started: Instant,
    mode: LongOutputMode,
) -> Result<(u64, Duration, Duration, Duration), String> {
    let mut bytes = 0u64;
    let mut chunks = 0usize;
    let mut output_started = None;
    let mut append_elapsed = Duration::ZERO;
    let mut transcript = VecDeque::with_capacity(2_000);
    let deadline = started + Duration::from_secs(12);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("ACP turn timed out".to_string());
        }
        let wait = remaining.min(Duration::from_millis(2));
        match receiver.recv_timeout(wait) {
            Ok(AgentSessionEvent::MessageChunk { text, .. }) => {
                output_started.get_or_insert_with(Instant::now);
                bytes += text.len() as u64;
                chunks += 1;
                if matches!(mode, LongOutputMode::Enabled) {
                    let append_started = Instant::now();
                    transcript.push_back(text);
                    while transcript.len() > 2_000 {
                        transcript.pop_front();
                    }
                    append_elapsed += append_started.elapsed();
                }
                memory.maybe_refresh(chunks);
            }
            Ok(AgentSessionEvent::TurnCompleted { stop_reason, .. }) => {
                if stop_reason != AgentStopReason::EndTurn {
                    return Err(format!("unexpected stop reason: {stop_reason:?}"));
                }
                let output_elapsed = output_started.map_or(Duration::ZERO, |start| start.elapsed());
                if matches!(mode, LongOutputMode::Enabled) {
                    if bytes != (LONG_CHUNK_BYTES * LONG_CHUNKS) as u64 {
                        return Err(format!("unexpected long output size: {bytes}"));
                    }
                }
                return Ok((bytes, started.elapsed(), output_elapsed, append_elapsed));
            }
            Ok(AgentSessionEvent::TurnCancelled { .. } | AgentSessionEvent::Error { .. }) => {
                return Err("ACP turn failed".to_string());
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => memory.refresh(),
            Err(RecvTimeoutError::Disconnected) => {
                return Err("ACP event channel closed during turn".to_string());
            }
        }
    }
}

struct MemoryProbe {
    system: System,
    pid: Pid,
    peak: u64,
}

impl MemoryProbe {
    fn new(pid: u32) -> Self {
        let mut system = System::new();
        let pid = Pid::from_u32(pid);
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        let peak = system.process(pid).map_or(0, |process| process.memory());
        Self { system, pid, peak }
    }

    fn maybe_refresh(&mut self, chunks: usize) {
        if chunks % 16 == 0 {
            self.refresh();
        }
    }

    fn refresh(&mut self) {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            true,
            ProcessRefreshKind::nothing().with_memory(),
        );
        if let Some(process) = self.system.process(self.pid) {
            self.peak = self.peak.max(process.memory());
        }
    }
}

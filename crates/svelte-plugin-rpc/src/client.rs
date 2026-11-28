use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use svelte_ast::{ComponentIr, EmitOptions, ExprTable, GeneratedOutput, ScriptInfo, Span};

use crate::config::PluginConfig;
use crate::error::PluginError;
use crate::protocol::{EachHeaderResult, InitializeResult, Request, ScanResult, decode_response};

/// A persistent newline-delimited JSON-RPC connection to one plugin process.
///
/// Clones share the same child, stdin/stdout stream, request-id sequence, and
/// stderr capture. Calls are serialized, so this type is safe to share between
/// the frontend and generator adapters.
#[derive(Clone)]
pub struct PluginClient {
    session: Arc<Session>,
    metadata: InitializeResult,
}

impl PluginClient {
    /// Spawn a plugin and perform its `initialize` request.
    pub fn launch(config: PluginConfig) -> Result<Self, PluginError> {
        let session = Arc::new(Session::spawn(config)?);
        let metadata = session.call("initialize", None)?;
        Ok(Self { session, metadata })
    }

    pub fn metadata(&self) -> &InitializeResult {
        &self.metadata
    }

    pub fn lang_id(&self) -> Option<&str> {
        self.metadata.lang_id.as_deref()
    }

    pub fn target_id(&self) -> Option<&str> {
        self.metadata.target_id.as_deref()
    }

    pub fn supported_frontends(&self) -> Option<&[String]> {
        self.metadata.supported_frontends.as_deref()
    }

    pub fn lexer_spec(&self) -> Option<&svelte_ast::LexerSpec> {
        self.metadata.lexer_spec.as_ref()
    }

    /// Invoke an arbitrary JSON-RPC method. Prefer the typed methods below when
    /// implementing a plugin adapter.
    pub fn call<T>(&self, method: &str, params: Option<Value>) -> Result<T, PluginError>
    where
        T: DeserializeOwned,
    {
        self.session.call(method, params)
    }

    pub fn scan_balanced_expr(&self, src: &str, start: usize) -> Result<usize, PluginError> {
        if start > src.len() || !src.is_char_boundary(start) {
            return Err(PluginError::protocol(
                "scan start is not a valid UTF-8 byte offset",
            ));
        }
        let result: ScanResult = self.call(
            "scan_balanced_expr",
            Some(json!({ "src": src, "start": start })),
        )?;
        if result.end < start || result.end > src.len() || !src.is_char_boundary(result.end) {
            return Err(PluginError::protocol(
                "scan result is not a valid UTF-8 byte offset at or after start",
            ));
        }
        Ok(result.end)
    }

    pub fn parse_each_header(
        &self,
        src: &str,
        header_span: Span,
        next_expr_id: u32,
    ) -> Result<EachHeaderResult, PluginError> {
        self.call(
            "parse_each_header",
            Some(json!({
                "src": src,
                "header_span": header_span,
                "next_expr_id": next_expr_id,
            })),
        )
    }

    pub fn analyze(
        &self,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, PluginError> {
        self.call(
            "analyze",
            Some(json!({
                "module_script": module_script,
                "instance_script": instance_script,
                "exprs": exprs,
            })),
        )
    }

    pub fn analyze_source(
        &self,
        source: &str,
        source_name: &str,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, PluginError> {
        self.call(
            "analyze",
            Some(json!({
                "source": source,
                "source_name": source_name,
                "module_script": module_script,
                "instance_script": instance_script,
                "exprs": exprs,
            })),
        )
    }

    pub fn generate(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, PluginError> {
        self.call(
            "generate",
            Some(json!({ "ir": ir, "script": script, "options": options })),
        )
    }

    pub fn generate_with_exprs(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        exprs: &ExprTable,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, PluginError> {
        self.call(
            "generate",
            Some(json!({ "ir": ir, "script": script, "exprs": exprs, "options": options })),
        )
    }

    /// Return all stderr bytes captured so far.
    ///
    /// A dedicated reader thread drains the pipe continuously, so a plugin
    /// cannot block merely by writing diagnostics to stderr.
    pub fn stderr(&self) -> Vec<u8> {
        self.session.stderr()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr()).into_owned()
    }

    pub fn stderr_error(&self) -> Option<String> {
        self.session.stderr_error()
    }

    /// Close stdin, wait for graceful exit, and kill the child if it exceeds
    /// the configured shutdown timeout. Repeated calls are harmless.
    pub fn shutdown(&self) -> Result<(), PluginError> {
        self.session.shutdown()
    }
}

struct Session {
    calls: Mutex<CallState>,
    process: Mutex<ProcessState>,
    shutdown_lock: Mutex<()>,
    closed: AtomicBool,
    shutdown_timeout: Duration,
    stderr: Arc<Mutex<StderrState>>,
}

struct CallState {
    next_id: u64,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

struct ProcessState {
    child: Option<Child>,
    stderr_done: Option<mpsc::Receiver<()>>,
    status: Option<ExitStatus>,
}

#[derive(Default)]
struct StderrState {
    bytes: Vec<u8>,
    error: Option<String>,
}

impl Session {
    fn spawn(config: PluginConfig) -> Result<Self, PluginError> {
        let mut command = config.command();
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| PluginError::protocol("could not open the plugin stdin pipe"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| PluginError::protocol("could not open the plugin stdout pipe"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| PluginError::protocol("could not open the plugin stderr pipe"))?;

        let stderr_state = Arc::new(Mutex::new(StderrState::default()));
        let (stderr_done, stderr_done_rx) = mpsc::channel();
        let reader_state = Arc::clone(&stderr_state);
        let reader = thread::Builder::new()
            .name("svelte-plugin-rpc-stderr".into())
            .spawn(move || capture_stderr(stderr, reader_state, stderr_done));
        if let Err(error) = reader {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.into());
        }

        Ok(Self {
            calls: Mutex::new(CallState {
                next_id: 1,
                stdin: Some(stdin),
                stdout: BufReader::new(stdout),
            }),
            process: Mutex::new(ProcessState {
                child: Some(child),
                stderr_done: Some(stderr_done_rx),
                status: None,
            }),
            shutdown_lock: Mutex::new(()),
            closed: AtomicBool::new(false),
            shutdown_timeout: config.shutdown_timeout_value(),
            stderr: stderr_state,
        })
    }

    fn call<T>(&self, method: &str, params: Option<Value>) -> Result<T, PluginError>
    where
        T: DeserializeOwned,
    {
        let mut state = lock(&self.calls)?;
        if self.closed.load(Ordering::Acquire) {
            return Err(PluginError::Closed);
        }

        let id = state.next_id;
        state.next_id = state
            .next_id
            .checked_add(1)
            .ok_or_else(|| PluginError::protocol("request id overflow"))?;
        let request = Request {
            jsonrpc: "2.0",
            id,
            method,
            params,
        };
        let mut payload = serde_json::to_vec(&request)?;
        payload.push(b'\n');

        let stdin = state.stdin.as_mut().ok_or(PluginError::Closed)?;
        if let Err(error) = stdin.write_all(&payload).and_then(|_| stdin.flush()) {
            self.closed.store(true, Ordering::Release);
            return Err(error.into());
        }

        let mut line = String::new();
        let read = match state.stdout.read_line(&mut line) {
            Ok(read) => read,
            Err(error) => {
                self.closed.store(true, Ordering::Release);
                return Err(error.into());
            }
        };
        if read == 0 {
            self.closed.store(true, Ordering::Release);
            return Err(PluginError::protocol(
                "plugin closed stdout before returning a response",
            ));
        }

        let result = match decode_response(&line, id) {
            Ok(result) => result,
            Err(PluginError::Rpc(error)) => return Err(PluginError::Rpc(error)),
            Err(error) => {
                self.closed.store(true, Ordering::Release);
                return Err(error);
            }
        };
        match serde_json::from_value::<T>(result) {
            Ok(result) => Ok(result),
            Err(error) => {
                self.closed.store(true, Ordering::Release);
                Err(PluginError::protocol(format!(
                    "invalid result for {method}: {error}"
                )))
            }
        }
    }

    fn stderr(&self) -> Vec<u8> {
        lock_or_recover(&self.stderr).bytes.clone()
    }

    fn stderr_error(&self) -> Option<String> {
        lock_or_recover(&self.stderr).error.clone()
    }

    fn shutdown(&self) -> Result<(), PluginError> {
        let _shutdown_guard = lock_or_recover(&self.shutdown_lock);
        self.closed.store(true, Ordering::Release);

        // Waiting for an in-flight call keeps stdin/stdout ownership stable.
        // Closed prevents new calls from entering once the flag is visible.
        {
            let mut calls = lock_or_recover(&self.calls);
            drop(calls.stdin.take());
        }

        let mut process = lock_or_recover(&self.process);
        let Some(mut child) = process.child.take() else {
            return if process.status.is_some() {
                Ok(())
            } else {
                Err(PluginError::protocol("plugin process is unavailable"))
            };
        };

        let wait_result = wait_for_exit(&mut child, self.shutdown_timeout);
        if wait_result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        process.status = Some(wait_result?);

        if let Some(done) = process.stderr_done.take() {
            // Do not join indefinitely: a grandchild can inherit the stderr
            // handle even after the plugin itself exits. The reader detaches
            // safely if that happens and retains its own capture buffer.
            let _ = done.recv_timeout(self.shutdown_timeout);
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn capture_stderr(mut stderr: ChildStderr, state: Arc<Mutex<StderrState>>, done: mpsc::Sender<()>) {
    let mut buffer = [0_u8; 8192];
    let result = loop {
        match stderr.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(count) => {
                let mut state = lock_or_recover(&state);
                state.bytes.extend_from_slice(&buffer[..count]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => break Err(error),
        }
    };
    if let Err(error) = result {
        let mut state = lock_or_recover(&state);
        state.error = Some(error.to_string());
    }
    let _ = done.send(());
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> Result<ExitStatus, PluginError> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            match child.kill() {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
                Err(error) => return Err(error.into()),
            }
            return child.wait().map_err(Into::into);
        }
        thread::sleep(Duration::from_millis(10).min(timeout - elapsed));
    }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>, PluginError> {
    mutex.lock().map_err(|_| PluginError::MutexPoisoned)
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

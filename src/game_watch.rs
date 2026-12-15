//! Follows the running game without the window having to poll it, and decides how the launcher
//! behaves while it runs.

use crate::Res;
use std::process::Child;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

/// What the launcher window does once Minecraft has started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AfterLaunch {
    #[default]
    KeepOpen,
    Minimize,
    Close,
}

impl AfterLaunch {
    pub const ALL: [AfterLaunch; 3] = [Self::KeepOpen, Self::Minimize, Self::Close];
    pub fn key(self) -> &'static str {
        match self { Self::KeepOpen => "keep_open", Self::Minimize => "minimize", Self::Close => "close" }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == key)
    }
    pub fn label(self) -> &'static str {
        match self { Self::KeepOpen => "Keep launcher open", Self::Minimize => "Minimize", Self::Close => "Close" }
    }
}

/// The window only changes after a launch that actually started the game.
pub fn action_after_launch(choice: AfterLaunch, launched: bool) -> AfterLaunch {
    if launched { choice } else { AfterLaunch::KeepOpen }
}

pub fn should_animate(pause_while_playing: bool, game_running: bool) -> bool {
    !(pause_while_playing && game_running)
}

/// How often the non-Windows fallback checks whether the game is still there.
const POLL: Duration = Duration::from_secs(2);

type Shared = Arc<Mutex<Option<Child>>>;

/// The lock is only ever held briefly, so Stop never waits for the watcher.
fn lock(child: &Shared) -> MutexGuard<'_, Option<Child>> {
    child.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A game that is running. Dropping this leaves the game running.
pub struct RunningGame {
    child: Shared,
}

impl RunningGame {
    /// Starts a background thread that calls `on_exit` once, when the game has ended.
    pub fn watch(child: Child, on_exit: impl FnOnce(Res<()>) + Send + 'static) -> Self {
        let child: Shared = Arc::new(Mutex::new(Some(child)));
        let watched = child.clone();
        thread::spawn(move || on_exit(wait_for_exit(&watched)));
        RunningGame { child }
    }

    /// Force-stops the game. Succeeds if it has already ended.
    pub fn stop(&self) -> Res<()> {
        let mut guard = lock(&self.child);
        if let Some(child) = guard.as_mut() {
            child.kill().map_err(|e| format!("Could not stop Minecraft: {}", e))?;
            let _ = child.wait();
            *guard = None;
        }
        Ok(())
    }
}

fn wait_for_exit(shared: &Shared) -> Res<()> {
    // Windows can sleep until the process ends. If that fails, the loop below still works.
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        let handle = lock(shared).as_ref().and_then(|c| c.as_handle().try_clone_to_owned().ok());
        if let Some(handle) = handle {
            crate::winsys::wait_for_process(&handle);
        }
    }
    loop {
        {
            let mut guard = lock(shared);
            let Some(child) = guard.as_mut() else { return Ok(()) };
            match child.try_wait() {
                Ok(Some(_)) => {
                    *guard = None;
                    return Ok(());
                }
                Ok(None) => {}
                Err(e) => return Err(format!("Could not monitor Minecraft: {}", e)),
            }
        }
        thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_and_animation_decisions() {
        for choice in AfterLaunch::ALL {
            assert_eq!(action_after_launch(choice, true), choice);
            assert_eq!(action_after_launch(choice, false), AfterLaunch::KeepOpen);
            assert_eq!(AfterLaunch::from_key(choice.key()), Some(choice));
        }
        assert!(should_animate(true, false) && should_animate(false, true) && should_animate(false, false));
        assert!(!should_animate(true, true));
    }

    #[cfg(unix)]
    fn shell(script: &str) -> Child {
        std::process::Command::new("/bin/sh").args(["-c", script]).spawn().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn watcher_reports_a_game_that_ends_by_itself() {
        let (tx, rx) = std::sync::mpsc::channel();
        let game = RunningGame::watch(shell("sleep 0.2"), move |r| { let _ = tx.send(r); });
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(Ok(())));
        assert_eq!(game.stop(), Ok(())); // stopping an ended game is harmless
    }

    #[cfg(unix)]
    #[test]
    fn stop_kills_the_game_and_the_watcher_notices() {
        let (tx, rx) = std::sync::mpsc::channel();
        let game = RunningGame::watch(shell("exec sleep 60"), move |r| { let _ = tx.send(r); });
        let started = std::time::Instant::now();
        game.stop().unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(Ok(())));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}

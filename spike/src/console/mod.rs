mod inspire;
mod emit;
mod probe;
mod pty;
mod runs;

use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    schedule.command("inspire").hourly();
}

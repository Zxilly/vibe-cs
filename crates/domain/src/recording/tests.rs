use super::*;

#[test]
fn terminal_jobs_do_not_transition() {
    for state in [
        JobStatus::Completed,
        JobStatus::Failed,
        JobStatus::Cancelled,
    ] {
        assert!(state.is_terminal());
        for next in [
            JobStatus::Queued,
            JobStatus::Preparing,
            JobStatus::Running,
            JobStatus::Cancelling,
            JobStatus::Completed,
            JobStatus::Failed,
            JobStatus::Cancelled,
        ] {
            assert!(!state.can_transition_to(next));
        }
    }
}

#[test]
fn active_job_transitions_follow_the_state_machine() {
    assert!(JobStatus::Queued.can_transition_to(JobStatus::Preparing));
    assert!(JobStatus::Preparing.can_transition_to(JobStatus::Running));
    assert!(JobStatus::Running.can_transition_to(JobStatus::Completed));
    assert!(JobStatus::Running.can_transition_to(JobStatus::Cancelling));
    assert!(JobStatus::Cancelling.can_transition_to(JobStatus::Cancelled));
    assert!(!JobStatus::Queued.can_transition_to(JobStatus::Completed));
}

// Package jobs tracks the lifecycle of a background repo-migration job:
// one record per async /api/v1/repos/migrate call, from "queued" through
// "done" or "failed". It is deliberately storage-agnostic — see Store.
package jobs

import "time"

// Status is one of the fixed lifecycle states a Job moves through, always
// forward (never back to an earlier state).
type Status string

const (
	// StatusQueued is set the instant a job is created, before the
	// placeholder repo exists on Rithub.
	StatusQueued Status = "queued"
	// StatusCreatingRepo is set while the empty placeholder repo is
	// being created on Rithub.
	StatusCreatingRepo Status = "creating_repo"
	// StatusCloning is set while the source repo is being mirror-cloned
	// to local disk.
	StatusCloning Status = "cloning"
	// StatusPushing is set while the cloned content is being mirror-
	// pushed into the placeholder repo.
	StatusPushing Status = "pushing"
	// StatusDone is a terminal state: the repo is fully migrated and
	// ready to use.
	StatusDone Status = "done"
	// StatusFailed is a terminal state: Error explains why.
	StatusFailed Status = "failed"
)

// Terminal reports whether s is a final state (Done or Failed) — callers
// polling the status endpoint can stop polling once this is true.
func (s Status) Terminal() bool {
	return s == StatusDone || s == StatusFailed
}

// Job is one async migration's full tracked state. All fields are set by
// the server; nothing here is user-supplied beyond what the original
// request asked for (RepoOwner/RepoName/CloneAddr, echoed back for the
// caller's convenience when polling).
type Job struct {
	ID        string    `json:"id"`
	Status    Status    `json:"status"`
	RepoOwner string    `json:"repo_owner"`
	RepoName  string    `json:"repo_name"`
	CloneAddr string    `json:"clone_addr"`
	HTMLURL   string    `json:"html_url,omitempty"`
	Error     string    `json:"error,omitempty"`
	CreatedAt time.Time `json:"created_at"`
	UpdatedAt time.Time `json:"updated_at"`
}

// Clone returns a deep (field-wise — Job has no pointer/slice fields, so a
// plain copy already is one) copy, so callers reading a Job from the store
// can never observe or cause a data race by mutating what they got back.
func (j Job) Clone() Job {
	return j
}

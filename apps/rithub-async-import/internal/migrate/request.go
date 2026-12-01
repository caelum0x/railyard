// Package migrate implements the async-import HTTP surface: a drop-in
// POST /api/v1/repos/migrate that behaves exactly like upstream Rithub's
// own endpoint unless the caller opts into async:true, plus a status
// endpoint for polling an async job.
package migrate

import "fmt"

// Request mirrors the fields of Rithub's own api.MigrateRepoOptions that
// this service reads, plus one field Rithub doesn't have: Async. Any
// request with Async omitted/false is forwarded byte-for-byte to the real
// endpoint and its response relayed verbatim — existing callers (the rit
// CLI's own direct calls, any script still hitting this path without the
// new flag) see no behavior change.
type Request struct {
	CloneAddr    string `json:"clone_addr"`
	RepoOwner    string `json:"repo_owner"`
	RepoName     string `json:"repo_name"`
	Service      string `json:"service,omitempty"`
	AuthUsername string `json:"auth_username,omitempty"`
	AuthPassword string `json:"auth_password,omitempty"`
	AuthToken    string `json:"auth_token,omitempty"`
	Mirror       bool   `json:"mirror,omitempty"`
	Private      bool   `json:"private,omitempty"`
	Description  string `json:"description,omitempty"`
	Wiki         bool   `json:"wiki,omitempty"`
	Milestones   bool   `json:"milestones,omitempty"`
	Labels       bool   `json:"labels,omitempty"`
	Issues       bool   `json:"issues,omitempty"`
	PullRequests bool   `json:"pull_requests,omitempty"`
	Releases     bool   `json:"releases,omitempty"`

	// Async opts into the new 202-and-poll path. It is not part of
	// Rithub's own request schema, so the zero value (false) always
	// means "behave exactly like before".
	Async bool `json:"async,omitempty"`
}

// metadataRequested reports whether req asks for anything this service's
// async path cannot (yet) carry over — see worker.go's comment on why
// git push --mirror alone can't bring issues/PRs/wiki/releases with it.
func (r Request) metadataRequested() bool {
	return r.Wiki || r.Milestones || r.Labels || r.Issues || r.PullRequests || r.Releases
}

// validate checks the fields the async path actually depends on. Full
// schema validation (e.g. a well-formed clone_addr) is left to the
// upstream engine for the sync path; the async path does its own minimal
// check because it acts on these fields before ever reaching upstream.
func (r Request) validate() error {
	if r.CloneAddr == "" {
		return fmt.Errorf("clone_addr is required")
	}
	if r.RepoName == "" {
		return fmt.Errorf("repo_name is required")
	}
	if r.Mirror {
		return fmt.Errorf("async migrate does not support mirror:true yet (continuous sync needs upstream's own mirror machinery) — use the sync endpoint (async:false) for mirrors")
	}
	if r.metadataRequested() {
		return fmt.Errorf("async migrate only carries git content (branches/tags/commits) today, not wiki/issues/pull_requests/releases/milestones/labels — omit those flags, or use the sync endpoint (async:false) to get them")
	}
	return nil
}

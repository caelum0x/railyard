package jobs

import (
	"path/filepath"
	"testing"
	"time"
)

func TestStore_CreateGetUpdate(t *testing.T) {
	store, err := NewStore("")
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	job := Job{ID: "abc", Status: StatusQueued, RepoOwner: "o", RepoName: "r", CreatedAt: time.Now().UTC()}
	if err := store.Create(job); err != nil {
		t.Fatalf("Create: %v", err)
	}

	got, ok := store.Get("abc")
	if !ok {
		t.Fatal("Get: not found")
	}
	if got.Status != StatusQueued {
		t.Fatalf("Status = %q, want queued", got.Status)
	}

	if err := store.Update("abc", func(j *Job) { j.Status = StatusDone }); err != nil {
		t.Fatalf("Update: %v", err)
	}
	got, _ = store.Get("abc")
	if got.Status != StatusDone {
		t.Fatalf("Status after update = %q, want done", got.Status)
	}

	if err := store.Update("missing", func(j *Job) {}); err == nil {
		t.Fatal("Update on a missing job should error")
	}

	if _, ok := store.Get("missing"); ok {
		t.Fatal("Get on a missing job should report not-found")
	}
}

func TestStore_PersistenceSurvivesReload(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "jobs.json")

	store, err := NewStore(path)
	if err != nil {
		t.Fatalf("NewStore: %v", err)
	}
	job := Job{ID: "xyz", Status: StatusCloning, RepoOwner: "o", RepoName: "r", CreatedAt: time.Now().UTC()}
	if err := store.Create(job); err != nil {
		t.Fatalf("Create: %v", err)
	}

	reloaded, err := NewStore(path)
	if err != nil {
		t.Fatalf("NewStore (reload): %v", err)
	}
	got, ok := reloaded.Get("xyz")
	if !ok {
		t.Fatal("job did not survive reload")
	}
	if got.Status != StatusCloning {
		t.Fatalf("Status after reload = %q, want cloning", got.Status)
	}
}

func TestNewID_Unique(t *testing.T) {
	a, err := NewID()
	if err != nil {
		t.Fatalf("NewID: %v", err)
	}
	b, err := NewID()
	if err != nil {
		t.Fatalf("NewID: %v", err)
	}
	if a == b {
		t.Fatal("NewID produced the same id twice")
	}
	if a == "" {
		t.Fatal("NewID produced an empty id")
	}
}

func TestStatusTerminal(t *testing.T) {
	for status, want := range map[Status]bool{
		StatusQueued:       false,
		StatusCreatingRepo: false,
		StatusCloning:      false,
		StatusPushing:      false,
		StatusDone:         true,
		StatusFailed:       true,
	} {
		if got := status.Terminal(); got != want {
			t.Errorf("Status(%q).Terminal() = %v, want %v", status, got, want)
		}
	}
}

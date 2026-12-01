// Command async-import runs the Rithub async-import sidecar: a drop-in
// POST /api/v1/repos/migrate that behaves exactly like upstream Rithub's
// own endpoint unless a caller opts into async:true, in which case it
// creates the destination repo immediately, returns 202 with a status
// URL, and runs the actual clone+push in the background — so a caller
// going through Cloudflare's edge (rithub.dev) never again times out on
// a big repo's migrate request.
//
// See ../../README.md for the full design, scope, and deploy notes.
// This binary is not wired into production routing yet (that's a
// separate, deliberately out-of-scope deploy step) — this is the service
// to wire in.
package main

import (
	"context"
	"log"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"
	"time"

	"github.com/caelum0x/railyard/apps/rithub-async-import/internal/ritclient"
	"github.com/caelum0x/railyard/apps/rithub-async-import/internal/jobs"
	"github.com/caelum0x/railyard/apps/rithub-async-import/internal/migrate"
)

func main() {
	logger := log.New(os.Stderr, "async-import: ", log.LstdFlags)

	listenAddr := envOr("ASYNC_IMPORT_LISTEN_ADDR", ":3360")
	// RIT_API_BASE must be the engine's own loopback address (e.g.
	// http://127.0.0.1:3350 on railyard-box), never rithub.dev — the
	// whole point of this service is to keep Cloudflare's edge off the
	// request path for the slow part of a migration. GITEA_API_BASE is
	// read as a fallback only, so an unrotated systemd/pm2 env file keeps
	// working until it's renamed on the box.
	ritBase := envOr("RIT_API_BASE", envOr("GITEA_API_BASE", "http://127.0.0.1:3350"))
	jobsPath := envOr("ASYNC_IMPORT_JOBS_FILE", filepath.Join(os.TempDir(), "rithub-async-import-jobs.json"))

	store, err := jobs.NewStore(jobsPath)
	if err != nil {
		logger.Fatalf("opening job store: %v", err)
	}

	client := ritclient.New(ritBase, &http.Client{Timeout: 30 * time.Second})

	runner := &migrate.Runner{Store: store, Upstream: client, UpstreamBase: ritBase}

	handler := &migrate.Handler{
		Upstream:     client,
		Store:        store,
		UpstreamBase: ritBase,
		HTTPClient:   &http.Client{Timeout: 10 * time.Minute}, // sync-passthrough path only
		Worker:       runner.Run,
		Logger:       logger,
	}

	mux := http.NewServeMux()
	mux.HandleFunc("/api/v1/repos/migrate", handler.ServeMigrate)
	mux.HandleFunc("/api/v1/repos/migrate/status/{id}", handler.ServeStatus)
	mux.HandleFunc("/healthz", func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte("ok"))
	})

	srv := &http.Server{
		Addr:              listenAddr,
		Handler:           mux,
		ReadHeaderTimeout: 10 * time.Second,
	}

	go func() {
		logger.Printf("listening on %s, upstream Rithub at %s, jobs file %s", listenAddr, ritBase, jobsPath)
		if err := srv.ListenAndServe(); err != nil && err != http.ErrServerClosed {
			logger.Fatalf("serve: %v", err)
		}
	}()

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	<-ctx.Done()

	shutdownCtx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := srv.Shutdown(shutdownCtx); err != nil {
		logger.Printf("shutdown: %v", err)
	}
}

func envOr(key, fallback string) string {
	if v := os.Getenv(key); v != "" {
		return v
	}
	return fallback
}

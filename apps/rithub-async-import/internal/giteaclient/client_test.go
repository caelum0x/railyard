package giteaclient

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestAuthenticatedUser(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/v1/user" {
			t.Fatalf("path = %q", r.URL.Path)
		}
		if r.Header.Get("Authorization") != "token t1" {
			t.Fatalf("Authorization = %q", r.Header.Get("Authorization"))
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(User{Login: "caelum0x"})
	}))
	defer srv.Close()

	c := New(srv.URL, nil)
	u, err := c.AuthenticatedUser(context.Background(), "t1")
	if err != nil {
		t.Fatalf("AuthenticatedUser: %v", err)
	}
	if u.Login != "caelum0x" {
		t.Fatalf("Login = %q", u.Login)
	}
}

func TestAuthenticatedUser_RelaysErrorStatusAndBody(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusUnauthorized)
		_, _ = w.Write([]byte(`{"message":"bad credentials"}`))
	}))
	defer srv.Close()

	c := New(srv.URL, nil)
	_, err := c.AuthenticatedUser(context.Background(), "bad")
	if err == nil {
		t.Fatal("expected an error")
	}
	apiErr, ok := err.(*APIError)
	if !ok {
		t.Fatalf("err = %T, want *APIError", err)
	}
	if apiErr.Status != http.StatusUnauthorized {
		t.Fatalf("Status = %d", apiErr.Status)
	}
	if string(apiErr.Body) != `{"message":"bad credentials"}` {
		t.Fatalf("Body = %q", apiErr.Body)
	}
}

func TestCreateEmptyRepo_UserVsOrgPath(t *testing.T) {
	var gotPath string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotPath = r.URL.Path
		var opts CreateRepoOptions
		_ = json.NewDecoder(r.Body).Decode(&opts)
		if opts.AutoInit {
			t.Fatal("AutoInit should be false for a migration placeholder")
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(Repo{FullName: "owner/" + opts.Name, HTMLURL: "https://rithub.dev/owner/" + opts.Name})
	}))
	defer srv.Close()

	c := New(srv.URL, nil)

	if _, err := c.CreateEmptyRepo(context.Background(), "t", "caelum0x", CreateRepoOptions{Name: "hi"}, false); err != nil {
		t.Fatalf("CreateEmptyRepo (user): %v", err)
	}
	if gotPath != "/api/v1/user/repos" {
		t.Fatalf("user repo path = %q", gotPath)
	}

	if _, err := c.CreateEmptyRepo(context.Background(), "t", "rithub", CreateRepoOptions{Name: "hi"}, true); err != nil {
		t.Fatalf("CreateEmptyRepo (org): %v", err)
	}
	if gotPath != "/api/v1/orgs/rithub/repos" {
		t.Fatalf("org repo path = %q", gotPath)
	}
}

func TestUpdateRepoDescription(t *testing.T) {
	var gotBody map[string]string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPatch {
			t.Fatalf("method = %s", r.Method)
		}
		if r.URL.Path != "/api/v1/repos/caelum0x/hi" {
			t.Fatalf("path = %q", r.URL.Path)
		}
		_ = json.NewDecoder(r.Body).Decode(&gotBody)
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	c := New(srv.URL, nil)
	if err := c.UpdateRepoDescription(context.Background(), "t", "caelum0x", "hi", "a real repo"); err != nil {
		t.Fatalf("UpdateRepoDescription: %v", err)
	}
	if gotBody["description"] != "a real repo" {
		t.Fatalf("body = %v", gotBody)
	}
}

package migrate

import (
	"strings"
	"testing"
)

func TestRequestValidate(t *testing.T) {
	cases := []struct {
		name    string
		req     Request
		wantErr string // substring, "" means no error expected
	}{
		{
			name: "minimal valid",
			req:  Request{CloneAddr: "https://github.com/octocat/Hello-World.git", RepoName: "hello"},
		},
		{
			name:    "missing clone_addr",
			req:     Request{RepoName: "hello"},
			wantErr: "clone_addr",
		},
		{
			name:    "missing repo_name",
			req:     Request{CloneAddr: "https://github.com/octocat/Hello-World.git"},
			wantErr: "repo_name",
		},
		{
			name:    "mirror rejected",
			req:     Request{CloneAddr: "https://github.com/octocat/Hello-World.git", RepoName: "hello", Mirror: true},
			wantErr: "mirror",
		},
		{
			name:    "issues metadata rejected",
			req:     Request{CloneAddr: "https://github.com/octocat/Hello-World.git", RepoName: "hello", Issues: true},
			wantErr: "wiki/issues",
		},
		{
			name:    "wiki metadata rejected",
			req:     Request{CloneAddr: "https://github.com/octocat/Hello-World.git", RepoName: "hello", Wiki: true},
			wantErr: "wiki/issues",
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			err := tc.req.validate()
			if tc.wantErr == "" {
				if err != nil {
					t.Fatalf("validate() = %v, want nil", err)
				}
				return
			}
			if err == nil {
				t.Fatalf("validate() = nil, want error containing %q", tc.wantErr)
			}
			if !strings.Contains(err.Error(), tc.wantErr) {
				t.Fatalf("validate() = %q, want it to contain %q", err.Error(), tc.wantErr)
			}
		})
	}
}

package migrate

import "strings"

// bearerToken extracts the token from an incoming Authorization header,
// accepting Rithub's own "token <t>" scheme and the more generic
// "Bearer <t>", which is all the async opt-in path needs to support (the
// sync passthrough path never parses this header at all — it just
// forwards it unchanged).
func bearerToken(header string) (string, bool) {
	for _, prefix := range []string{"token ", "Token ", "Bearer ", "bearer "} {
		if strings.HasPrefix(header, prefix) {
			token := strings.TrimSpace(header[len(prefix):])
			if token != "" {
				return token, true
			}
		}
	}
	return "", false
}

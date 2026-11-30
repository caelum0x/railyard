package migrate

import "net/http"

// ServeStatus handles GET /api/v1/repos/migrate/status/{id}.
func (h *Handler) ServeStatus(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeError(w, http.StatusMethodNotAllowed, "method not allowed")
		return
	}
	id := r.PathValue("id")
	if id == "" {
		writeError(w, http.StatusBadRequest, "missing job id")
		return
	}
	job, ok := h.Store.Get(id)
	if !ok {
		writeError(w, http.StatusNotFound, "no such migration job")
		return
	}
	writeJSON(w, http.StatusOK, job)
}

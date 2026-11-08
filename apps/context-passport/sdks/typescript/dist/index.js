// Typed client for Context Passport (Identity Lock): create -> edit(draft) ->
// lock(immutable) -> version -> resolve(provider, modality) -> generate AS
// passport (receipted Relay + signed provenance) -> audit.
//
// Priority SDK per ARCHITECTURE.md §8.6 ("TS-first... Menivor is the first
// heavy consumer and is TypeScript"). Mirrors the shape of the sibling
// @railyard/mint-sdk and @reelforge/vend-sdk clients in this monorepo.
export class PassportApiError extends Error {
    status;
    code;
    body;
    constructor(status, code, body, message) {
        super(message);
        this.status = status;
        this.code = code;
        this.body = body;
        this.name = "PassportApiError";
    }
}
export class PassportClient {
    baseUrl;
    apiKey;
    fetcher;
    constructor(options) {
        const url = new URL(options.baseUrl);
        if (url.protocol !== "http:" && url.protocol !== "https:") {
            throw new Error("baseUrl must be an absolute HTTP(S) URL");
        }
        this.baseUrl = options.baseUrl.replace(/\/+$/, "") + "/";
        this.apiKey = options.apiKey;
        this.fetcher = options.fetch ?? globalThis.fetch;
        if (!this.fetcher)
            throw new Error("PassportClient requires a Fetch API implementation");
    }
    /** Create a draft passport. Idempotent on `idempotency_key`. */
    create(input) {
        if (!input.idempotency_key.trim()) {
            throw new Error("idempotency_key must not be empty");
        }
        return this.request("POST", "v1/passports", input);
    }
    list(params = {}) {
        return this.request("GET", `v1/passports${query(params)}`);
    }
    get(id) {
        return this.request("GET", `v1/passports/${segment(id)}`);
    }
    /** Merge a typed patch into the head DRAFT. A locked head answers `409`. */
    updateDraft(id, patch) {
        return this.request("PATCH", `v1/passports/${segment(id)}`, patch);
    }
    /** Freeze the head version: validates rights, content-addresses it, immutable. */
    lock(id) {
        return this.request("POST", `v1/passports/${segment(id)}/lock`, {});
    }
    archive(id) {
        return this.request("POST", `v1/passports/${segment(id)}/archive`, {});
    }
    unarchive(id) {
        return this.request("POST", `v1/passports/${segment(id)}/unarchive`, {});
    }
    /** Branch a new draft from the locked head. */
    newVersion(id) {
        return this.request("POST", `v1/passports/${segment(id)}/versions`, {});
    }
    /** Full version history, oldest first. */
    versions(id) {
        return this.request("GET", `v1/passports/${segment(id)}/versions`);
    }
    version(id, version) {
        return this.request("GET", `v1/passports/${segment(id)}/versions/${version}`);
    }
    /** Resolve a locked version into provider-specific conditioning (no generation). */
    resolve(id, input) {
        return this.request("POST", `v1/passports/${segment(id)}/resolve`, input);
    }
    /** Generate AS this passport through Relay; records signed provenance. */
    generate(id, input) {
        return this.request("POST", `v1/passports/${segment(id)}/generate`, input);
    }
    /** Record a generation performed by another first-party surface, after re-verifying lock + signed settlement evidence. */
    attest(id, input) {
        return this.request("POST", `v1/passports/${segment(id)}/attest`, input);
    }
    generations(id) {
        return this.request("GET", `v1/passports/${segment(id)}/generations`);
    }
    /** The C2PA-aligned Content Credential manifest for one generation. */
    generationManifest(id, generationId) {
        return this.request("GET", `v1/passports/${segment(id)}/generations/${segment(generationId)}/manifest`);
    }
    registerArtifact(id, input) {
        return this.request("POST", `v1/passports/${segment(id)}/artifacts`, input);
    }
    artifacts(id) {
        return this.request("GET", `v1/passports/${segment(id)}/artifacts`);
    }
    artifact(id, artifactId) {
        return this.request("GET", `v1/passports/${segment(id)}/artifacts/${segment(artifactId)}`);
    }
    updateArtifact(id, artifactId, input) {
        return this.request("PATCH", `v1/passports/${segment(id)}/artifacts/${segment(artifactId)}`, input);
    }
    revokeArtifact(id, artifactId, reason) {
        return this.request("DELETE", `v1/passports/${segment(id)}/artifacts/${segment(artifactId)}`, reason === undefined ? undefined : { reason });
    }
    healthy() {
        return this.fetcher(new URL("healthz", this.baseUrl)).then((response) => response.ok);
    }
    async request(method, path, body) {
        const headers = new Headers({ Accept: "application/json", "X-API-Key": this.apiKey });
        if (body !== undefined)
            headers.set("Content-Type", "application/json");
        const response = await this.fetcher(new URL(path, this.baseUrl), {
            method,
            headers,
            ...(body === undefined ? {} : { body: JSON.stringify(body) }),
        });
        const payload = await response.json().catch(() => null);
        if (!response.ok || !isRecord(payload) || !("data" in payload)) {
            throw apiError(response.status, payload);
        }
        return payload.data;
    }
}
function query(params) {
    const qs = new URLSearchParams();
    for (const [key, value] of Object.entries(params)) {
        if (value !== undefined)
            qs.set(key, String(value));
    }
    const text = qs.toString();
    return text ? `?${text}` : "";
}
function apiError(status, payload) {
    const detail = isRecord(payload) && isRecord(payload.error) ? payload.error : null;
    const code = detail && typeof detail.code === "string" ? detail.code : "http_error";
    const message = detail && typeof detail.message === "string"
        ? detail.message
        : `Context Passport request failed with HTTP ${status}`;
    return new PassportApiError(status, code, payload, message);
}
function isRecord(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}
function segment(value) {
    return encodeURIComponent(value);
}

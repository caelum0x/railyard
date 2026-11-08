import assert from "node:assert/strict";
import test from "node:test";

import { PassportClient, PassportApiError } from "../dist/index.js";

function envelope(data) {
  return new Response(JSON.stringify({ data }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

function errorEnvelope(status, code, message) {
  return new Response(JSON.stringify({ error: { code, message } }), {
    status,
    headers: { "content-type": "application/json" },
  });
}

test("create sends the typed body and returns the flattened PassportView", async () => {
  const calls = [];
  const fetcher = async (url, init) => {
    calls.push({ url: String(url), init });
    return envelope({
      id: "pp_1",
      kind: "brand",
      owner: "menivor",
      status: "draft",
      version: 1,
      created_at: "2026-11-08T00:00:00Z",
      updated_at: "2026-11-08T00:00:00Z",
      head: {
        passport_id: "pp_1",
        version: 1,
        status: "draft",
        assets: { kind: "brand", palette: ["#111111"] },
        rights: { basis: "synthetic_original", disclosure: "required" },
        created_at: "2026-11-08T00:00:00Z",
        updated_at: "2026-11-08T00:00:00Z",
      },
    });
  };
  const client = new PassportClient({ baseUrl: "https://passport.example", apiKey: "k", fetch: fetcher });

  const view = await client.create({
    idempotency_key: "menivor:brand:acme",
    kind: "brand",
    owner: "menivor",
    assets: { kind: "brand", palette: ["#111111"], voice_tone: "confident" },
  });

  assert.equal(calls.length, 1);
  assert.equal(calls[0].url, "https://passport.example/v1/passports");
  assert.equal(calls[0].init.headers.get("X-API-Key"), "k");
  assert.deepEqual(JSON.parse(calls[0].init.body), {
    idempotency_key: "menivor:brand:acme",
    kind: "brand",
    owner: "menivor",
    assets: { kind: "brand", palette: ["#111111"], voice_tone: "confident" },
  });
  assert.equal(view.id, "pp_1");
  assert.equal(view.head.status, "draft");
  assert.deepEqual(view.head.assets, { kind: "brand", palette: ["#111111"] });
});

test("create rejects an empty idempotency key before any network call", async () => {
  let calls = 0;
  const client = new PassportClient({
    baseUrl: "https://passport.example",
    apiKey: "k",
    fetch: async () => {
      calls += 1;
      throw new Error("should not be called");
    },
  });
  assert.throws(
    () => client.create({ idempotency_key: "  ", kind: "character", owner: "menivor" }),
    /idempotency_key/,
  );
  assert.equal(calls, 0);
});

test("list encodes filter params into the querystring", async () => {
  const calls = [];
  const fetcher = async (url) => {
    calls.push(String(url));
    return envelope([]);
  };
  const client = new PassportClient({ baseUrl: "https://passport.example", apiKey: "k", fetch: fetcher });
  await client.list({ kind: "character", limit: 5, include_archived: true });
  const parsed = new URL(calls[0]);
  assert.equal(parsed.pathname, "/v1/passports");
  assert.equal(parsed.searchParams.get("kind"), "character");
  assert.equal(parsed.searchParams.get("limit"), "5");
  assert.equal(parsed.searchParams.get("include_archived"), "true");
});

test("generate AS passport returns the provenance record", async () => {
  const fetcher = async (url, init) => {
    assert.equal(new URL(url).pathname, "/v1/passports/pp_1/generate");
    assert.deepEqual(JSON.parse(init.body), {
      provider: "groq",
      modality: "text",
      prompt: "Write a launch tweet about the new drop.",
    });
    return envelope({
      id: "gen_1",
      passport_id: "pp_1",
      version: 2,
      provider: "groq",
      modality: "text",
      output_ref: "r2://gen_1",
      iptc_digital_source_type: "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia",
      disclosure_required: true,
      output_text: "Launch day. Same face, same voice, every provider.",
      created_at: "2026-11-08T00:00:00Z",
    });
  };
  const client = new PassportClient({ baseUrl: "https://passport.example", apiKey: "k", fetch: fetcher });
  const record = await client.generate("pp_1", {
    provider: "groq",
    modality: "text",
    prompt: "Write a launch tweet about the new drop.",
  });
  assert.equal(record.id, "gen_1");
  assert.equal(record.output_text, "Launch day. Same face, same voice, every provider.");
});

test("a non-2xx response with the error envelope raises a typed PassportApiError", async () => {
  const fetcher = async () => errorEnvelope(409, "version_locked", "this version is locked and immutable; branch a new version to edit");
  const client = new PassportClient({ baseUrl: "https://passport.example", apiKey: "k", fetch: fetcher });
  await assert.rejects(
    () => client.updateDraft("pp_1", { kind: "brand", voice_tone: "warmer" }),
    (error) => {
      assert.ok(error instanceof PassportApiError);
      assert.equal(error.status, 409);
      assert.equal(error.code, "version_locked");
      return true;
    },
  );
});

test("resolve, versions, and artifact routes are exposed with the expected paths", async () => {
  const calls = [];
  const fetcher = async (url, init) => {
    calls.push({ path: new URL(url).pathname, method: init?.method ?? "GET" });
    return envelope(new URL(url).pathname.endsWith("/versions") || new URL(url).pathname.endsWith("/artifacts") ? [] : {});
  };
  const client = new PassportClient({ baseUrl: "https://passport.example", apiKey: "k", fetch: fetcher });
  await client.resolve("pp_1", { provider: "heygen", modality: "video" });
  await client.versions("pp_1");
  await client.lock("pp_1");
  await client.newVersion("pp_1");
  await client.registerArtifact("pp_1", { provider: "heygen", kind: "avatar", artifact_ref: "avatar_123" });
  await client.artifacts("pp_1");
  assert.deepEqual(calls, [
    { path: "/v1/passports/pp_1/resolve", method: "POST" },
    { path: "/v1/passports/pp_1/versions", method: "GET" },
    { path: "/v1/passports/pp_1/lock", method: "POST" },
    { path: "/v1/passports/pp_1/versions", method: "POST" },
    { path: "/v1/passports/pp_1/artifacts", method: "POST" },
    { path: "/v1/passports/pp_1/artifacts", method: "GET" },
  ]);
});

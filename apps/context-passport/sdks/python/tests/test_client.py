import json
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

from railyard_context_passport import PassportApiError, PassportClient


class _Response:
    def __init__(self, body, *, status: int = 200) -> None:
        self.status = status
        self._body = json.dumps(body).encode()

    def __enter__(self):
        return self

    def __exit__(self, *_args):
        return False

    def read(self) -> bytes:
        return self._body


def _envelope(data):
    return _Response({"data": data})


def _http_error(status: int, code: str, message: str) -> HTTPError:
    body = json.dumps({"error": {"code": code, "message": message}}).encode()
    error = HTTPError("https://passport.example", status, message, {}, None)
    error.read = lambda: body  # type: ignore[method-assign]
    return error


class PassportClientTests(unittest.TestCase):
    def test_create_sends_typed_body_and_returns_flattened_view(self) -> None:
        captured = []

        def open_request(request, **_kwargs):
            captured.append(request)
            return _envelope(
                {
                    "id": "pp_1",
                    "kind": "brand",
                    "owner": "menivor",
                    "status": "draft",
                    "version": 1,
                    "created_at": "2026-11-08T00:00:00Z",
                    "updated_at": "2026-11-08T00:00:00Z",
                    "head": {
                        "passport_id": "pp_1",
                        "version": 1,
                        "status": "draft",
                        "assets": {"kind": "brand", "palette": ["#111111"]},
                        "rights": {"basis": "synthetic_original", "disclosure": "required"},
                        "created_at": "2026-11-08T00:00:00Z",
                        "updated_at": "2026-11-08T00:00:00Z",
                    },
                }
            )

        with patch("railyard_context_passport.client.urlopen", open_request):
            client = PassportClient("https://passport.example", "k")
            view = client.create(
                idempotency_key="menivor:brand:acme",
                kind="brand",
                owner="menivor",
                assets={"kind": "brand", "palette": ["#111111"], "voice_tone": "confident"},
            )

        self.assertEqual(len(captured), 1)
        request = captured[0]
        self.assertEqual(request.full_url, "https://passport.example/v1/passports")
        self.assertEqual(request.get_header("X-api-key"), "k")
        self.assertEqual(
            json.loads(request.data),
            {
                "idempotency_key": "menivor:brand:acme",
                "kind": "brand",
                "owner": "menivor",
                "assets": {"kind": "brand", "palette": ["#111111"], "voice_tone": "confident"},
            },
        )
        self.assertEqual(view["id"], "pp_1")
        self.assertEqual(view["head"]["status"], "draft")

    def test_create_rejects_empty_idempotency_key_before_any_network_call(self) -> None:
        calls = []

        def open_request(request, **_kwargs):
            calls.append(request)
            raise AssertionError("should not be called")

        with patch("railyard_context_passport.client.urlopen", open_request):
            client = PassportClient("https://passport.example", "k")
            with self.assertRaisesRegex(ValueError, "idempotency_key"):
                client.create(idempotency_key="   ", kind="character")
        self.assertEqual(calls, [])

    def test_list_encodes_filter_params_into_querystring(self) -> None:
        captured = []

        def open_request(request, **_kwargs):
            captured.append(request.full_url)
            return _envelope([])

        with patch("railyard_context_passport.client.urlopen", open_request):
            PassportClient("https://passport.example", "k").list(
                kind="character", limit=5, include_archived=True
            )

        self.assertEqual(len(captured), 1)
        self.assertTrue(captured[0].startswith("https://passport.example/v1/passports?"))
        self.assertIn("kind=character", captured[0])
        self.assertIn("limit=5", captured[0])
        self.assertIn("include_archived=True", captured[0])

    def test_generate_as_passport_returns_provenance_record(self) -> None:
        def open_request(request, **_kwargs):
            self.assertEqual(request.full_url, "https://passport.example/v1/passports/pp_1/generate")
            self.assertEqual(
                json.loads(request.data),
                {"provider": "groq", "modality": "text", "prompt": "Write a launch tweet about the new drop."},
            )
            return _envelope(
                {
                    "id": "gen_1",
                    "passport_id": "pp_1",
                    "version": 2,
                    "provider": "groq",
                    "modality": "text",
                    "output_ref": "r2://gen_1",
                    "iptc_digital_source_type": "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia",
                    "disclosure_required": True,
                    "output_text": "Launch day. Same face, same voice, every provider.",
                    "created_at": "2026-11-08T00:00:00Z",
                }
            )

        with patch("railyard_context_passport.client.urlopen", open_request):
            record = PassportClient("https://passport.example", "k").generate(
                "pp_1",
                provider="groq",
                modality="text",
                prompt="Write a launch tweet about the new drop.",
            )

        self.assertEqual(record["id"], "gen_1")
        self.assertEqual(record["output_text"], "Launch day. Same face, same voice, every provider.")

    def test_non_2xx_response_raises_typed_passport_api_error(self) -> None:
        def open_request(request, **_kwargs):
            raise _http_error(409, "version_locked", "this version is locked and immutable")

        with patch("railyard_context_passport.client.urlopen", open_request):
            client = PassportClient("https://passport.example", "k")
            with self.assertRaises(PassportApiError) as ctx:
                client.update_draft("pp_1", {"kind": "brand", "voice_tone": "warmer"})

        self.assertEqual(ctx.exception.status, 409)
        self.assertEqual(ctx.exception.code, "version_locked")

    def test_resolve_versions_lock_and_artifact_routes_use_expected_paths(self) -> None:
        calls = []

        def open_request(request, **_kwargs):
            calls.append((request.selector, request.get_method()))
            if request.selector.endswith("/versions") or request.selector.endswith("/artifacts"):
                return _envelope([])
            return _envelope({})

        with patch("railyard_context_passport.client.urlopen", open_request):
            client = PassportClient("https://passport.example", "k")
            client.resolve("pp_1", provider="heygen", modality="video")
            client.versions("pp_1")
            client.lock("pp_1")
            client.new_version("pp_1")
            client.register_artifact("pp_1", provider="heygen", kind="avatar", artifact_ref="avatar_123")
            client.artifacts("pp_1")

        self.assertEqual(
            calls,
            [
                ("/v1/passports/pp_1/resolve", "POST"),
                ("/v1/passports/pp_1/versions", "GET"),
                ("/v1/passports/pp_1/lock", "POST"),
                ("/v1/passports/pp_1/versions", "POST"),
                ("/v1/passports/pp_1/artifacts", "POST"),
                ("/v1/passports/pp_1/artifacts", "GET"),
            ],
        )

    def test_invalid_base_url_is_rejected(self) -> None:
        with self.assertRaises(ValueError):
            PassportClient("not-a-url", "k")


if __name__ == "__main__":
    unittest.main()

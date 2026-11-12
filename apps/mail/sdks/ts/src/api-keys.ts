import { Http, snake } from "./http";
import type { ApiKey, CreateApiKeyRequest, CreateApiKeyResponse, DeletedRef, ListResponse, RequestOptions, Result } from "./types";

const ALIASES = { domainId: "domain_id" };

/** `/api-keys` (full-access keys only). */
export class ApiKeys {
  constructor(private readonly http: Http) {}

  /** `POST /api-keys`: the `token` is returned once. */
  create(payload: CreateApiKeyRequest, options?: RequestOptions): Promise<Result<CreateApiKeyResponse>> {
    return this.http.post<CreateApiKeyResponse>("/api-keys", snake(payload as unknown as Record<string, unknown>, ALIASES), options);
  }

  /** `GET /api-keys` */
  list(options?: RequestOptions): Promise<Result<ListResponse<ApiKey>>> {
    return this.http.get<ListResponse<ApiKey>>("/api-keys", options);
  }

  /** `DELETE /api-keys/{id}`: revokes the key immediately. */
  remove(id: string, options?: RequestOptions): Promise<Result<DeletedRef>> {
    return this.http.delete<DeletedRef>(`/api-keys/${encodeURIComponent(id)}`, options);
  }
}

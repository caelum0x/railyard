import { Http, snake } from "./http";
import type {
  CreateDomainRequest,
  DeletedRef,
  Domain,
  DomainSummary,
  ListResponse,
  ObjectRef,
  RequestOptions,
  Result,
  UpdateDomainRequest,
} from "./types";

const ALIASES = { returnPath: "return_path", openTracking: "open_tracking", clickTracking: "click_tracking" };

/** `/domains` (full-access keys only). */
export class Domains {
  constructor(private readonly http: Http) {}

  /** `POST /domains`: returns the DNS records to publish. */
  create(payload: CreateDomainRequest, options?: RequestOptions): Promise<Result<Domain>> {
    return this.http.post<Domain>("/domains", snake(payload as unknown as Record<string, unknown>, ALIASES), options);
  }

  /** `GET /domains` */
  list(options?: RequestOptions): Promise<Result<ListResponse<DomainSummary>>> {
    return this.http.get<ListResponse<DomainSummary>>("/domains", options);
  }

  /** `GET /domains/{id}`: includes the per-record verification status. */
  get(id: string, options?: RequestOptions): Promise<Result<Domain>> {
    return this.http.get<Domain>(`/domains/${encodeURIComponent(id)}`, options);
  }

  /** `PATCH /domains/{id}`: toggle open / click tracking. */
  update(id: string, payload: UpdateDomainRequest, options?: RequestOptions): Promise<Result<ObjectRef>> {
    return this.http.patch<ObjectRef>(`/domains/${encodeURIComponent(id)}`, snake(payload as unknown as Record<string, unknown>, ALIASES), options);
  }

  /** `DELETE /domains/{id}` */
  remove(id: string, options?: RequestOptions): Promise<Result<DeletedRef>> {
    return this.http.delete<DeletedRef>(`/domains/${encodeURIComponent(id)}`, options);
  }

  /** `POST /domains/{id}/verify`: runs real DNS lookups; read the result with `get`. */
  verify(id: string, options?: RequestOptions): Promise<Result<ObjectRef>> {
    return this.http.post<ObjectRef>(`/domains/${encodeURIComponent(id)}/verify`, undefined, options);
  }
}

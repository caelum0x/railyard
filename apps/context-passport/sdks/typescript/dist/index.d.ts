export type PassportKind = "character" | "brand" | "persona" | "voice" | "style";
export type VersionStatus = "draft" | "locked";
export type Modality = "image" | "voice" | "video" | "text";
export type ConsentBasis = "synthetic_original" | "real_person_licensed" | "composite";
export type DisclosureLevel = "none" | "recommended" | "required";
export type ArtifactKind = "voice_clone" | "avatar" | "lora";
export type ArtifactStatus = "pending" | "ready" | "failed" | "revoked";
export interface Rights {
    basis: ConsentBasis;
    likeness_of?: string | null;
    consent_obtained?: boolean;
    consent_record_ref?: string | null;
    scope?: string[];
    prohibited_uses?: string[];
    term_start?: string | null;
    term_end?: string | null;
    territory?: string[];
    revocable?: boolean;
    disclosure: DisclosureLevel;
    iptc_digital_source_type?: string;
    /** Basis points of the settlement amount owed to the owner on third-party generate-AS (0..=10000). */
    royalty_bps?: number;
}
export interface CharacterAssets {
    kind: "character";
    face_refs: string[];
    voice_id?: string | null;
    avatar_ref?: string | null;
    lora_ref?: string | null;
    embedding_ref?: string | null;
    style?: string | null;
    personality?: string | null;
    wardrobe?: string | null;
}
export interface CharacterPatch {
    kind: "character";
    face_refs?: string[];
    voice_id?: string;
    avatar_ref?: string;
    lora_ref?: string;
    embedding_ref?: string;
    style?: string;
    personality?: string;
    wardrobe?: string;
}
export interface BrandAssets {
    kind: "brand";
    logo_ref?: string | null;
    /** Hex color strings. */
    palette: string[];
    typography?: string | null;
    watermark_ref?: string | null;
    voice_tone?: string | null;
}
export interface BrandPatch {
    kind: "brand";
    logo_ref?: string;
    palette?: string[];
    typography?: string;
    watermark_ref?: string;
    voice_tone?: string;
}
export interface PersonaAssets {
    kind: "persona";
    audience?: string | null;
    language?: string | null;
    /** Target platform conventions (tiktok, reels, shorts, ...). */
    platform?: string | null;
    hooks: string[];
}
export interface PersonaPatch {
    kind: "persona";
    audience?: string;
    language?: string;
    platform?: string;
    hooks?: string[];
}
export interface VoiceAssets {
    kind: "voice";
    sample_refs: string[];
    language?: string | null;
    accent?: string | null;
    delivery?: string | null;
    consent_evidence_ref?: string | null;
}
export interface VoicePatch {
    kind: "voice";
    sample_refs?: string[];
    language?: string;
    accent?: string;
    delivery?: string;
    consent_evidence_ref?: string;
}
export interface StyleAssets {
    kind: "style";
    style_refs: string[];
    palette: string[];
    descriptor?: string | null;
    medium?: string | null;
    negative_prompt?: string | null;
    lora_ref?: string | null;
    embedding_ref?: string | null;
}
export interface StylePatch {
    kind: "style";
    style_refs?: string[];
    palette?: string[];
    descriptor?: string;
    medium?: string;
    negative_prompt?: string;
    lora_ref?: string;
    embedding_ref?: string;
}
export type PassportAssets = CharacterAssets | BrandAssets | PersonaAssets | VoiceAssets | StyleAssets;
export type AssetsPatch = CharacterPatch | BrandPatch | PersonaPatch | VoicePatch | StylePatch;
export interface Passport {
    id: string;
    kind: PassportKind;
    owner: string;
    status: VersionStatus;
    version: number;
    created_at: string;
    updated_at: string;
    archived_at?: string | null;
}
export interface PassportVersion {
    passport_id: string;
    version: number;
    status: VersionStatus;
    assets: PassportAssets;
    rights: Rights;
    content_digest?: string | null;
    created_at: string;
    updated_at: string;
    locked_at?: string | null;
}
/** `Passport` flattened with its head version — the shape every read endpoint returns. */
export type PassportView = Passport & {
    head: PassportVersion;
};
export interface CreatePassportInput {
    /** Makes create safe to retry; the same key replays the original result. */
    idempotency_key: string;
    kind: PassportKind;
    /** Required for the operator key; a tenant key stamps its own owner automatically. */
    owner?: string;
    assets?: AssetsPatch;
    rights?: Rights;
}
export interface ListPassportsParams {
    owner?: string;
    kind?: PassportKind;
    limit?: number;
    include_archived?: boolean;
    archived_only?: boolean;
}
export interface ConditioningPayload {
    passport_id: string;
    version: number;
    provider: string;
    modality: Modality;
    reference_images?: string[];
    lora_ref?: string | null;
    embedding_ref?: string | null;
    avatar_ref?: string | null;
    reference_audio?: string[];
    voice_id?: string | null;
    style_prompt?: string | null;
    negative_prompt?: string | null;
    text_directives?: string[];
    extra?: Record<string, string>;
}
export interface SettlementReceiptProof {
    sequence: number;
    operation: string;
    operation_hash: string;
    amount_micros: number;
    receipt_hash: string;
    signature: string;
}
export interface SettlementAttestationProof {
    format: string;
    payload_base64url: string;
    digest_sha256: string;
    signer_key_id: string;
    signature_hex: string;
}
/** Signed Mint settlement evidence bound to one generation request. */
export interface PaymentEvidence {
    request_id: string;
    payer_account: string;
    receipt: SettlementReceiptProof;
    /** Required when attesting a generation performed outside this service. */
    attestation?: SettlementAttestationProof;
}
export interface GenerationRecord {
    id: string;
    passport_id: string;
    version: number;
    passport_content_digest?: string | null;
    provider: string;
    modality: string;
    output_ref: string;
    asset_hash?: string | null;
    iptc_digital_source_type: string;
    disclosure_required: boolean;
    mint_receipt_ref?: string | null;
    meter_receipt_ref?: string | null;
    royalty_receipt_ref?: string | null;
    payment_evidence?: PaymentEvidence | null;
    prompt?: string | null;
    output_text?: string | null;
    created_at: string;
}
export interface ResolveInput {
    provider: string;
    modality: Modality;
    /** Defaults to the current head version when omitted. */
    version?: number;
}
export interface GenerateInput {
    provider: string;
    modality: Modality;
    version?: number;
    /** What to produce as this passport (e.g. "Write a launch tweet about..."). */
    prompt?: string;
}
export interface AttestInput {
    provider: string;
    modality: Modality;
    version?: number;
    output_ref: string;
    asset_hash?: string;
    payment_evidence: PaymentEvidence;
    settled_at_ms: number;
}
export interface TrainedArtifact {
    id: string;
    passport_id: string;
    version: number;
    source_digest?: string | null;
    provider: string;
    kind: ArtifactKind;
    artifact_ref?: string | null;
    provider_model?: string | null;
    status: ArtifactStatus;
    failure_reason?: string | null;
    created_at: string;
    updated_at: string;
}
export interface RegisterArtifactInput {
    provider: string;
    kind: ArtifactKind;
    version?: number;
    artifact_ref?: string;
    provider_model?: string;
    status?: ArtifactStatus;
}
export interface UpdateArtifactInput {
    status: ArtifactStatus;
    artifact_ref?: string;
    provider_model?: string;
    failure_reason?: string;
}
export declare class PassportApiError extends Error {
    readonly status: number;
    readonly code: string;
    readonly body: unknown;
    constructor(status: number, code: string, body: unknown, message: string);
}
export interface PassportClientOptions {
    baseUrl: string;
    /** `X-API-Key`: the operator key, or a `PASSPORT_OWNER_KEYS` tenant key. */
    apiKey: string;
    fetch?: typeof globalThis.fetch;
}
export declare class PassportClient {
    readonly baseUrl: string;
    private readonly apiKey;
    private readonly fetcher;
    constructor(options: PassportClientOptions);
    /** Create a draft passport. Idempotent on `idempotency_key`. */
    create(input: CreatePassportInput): Promise<PassportView>;
    list(params?: ListPassportsParams): Promise<Passport[]>;
    get(id: string): Promise<PassportView>;
    /** Merge a typed patch into the head DRAFT. A locked head answers `409`. */
    updateDraft(id: string, patch: AssetsPatch): Promise<PassportView>;
    /** Freeze the head version: validates rights, content-addresses it, immutable. */
    lock(id: string): Promise<PassportView>;
    archive(id: string): Promise<PassportView>;
    unarchive(id: string): Promise<PassportView>;
    /** Branch a new draft from the locked head. */
    newVersion(id: string): Promise<PassportView>;
    /** Full version history, oldest first. */
    versions(id: string): Promise<PassportVersion[]>;
    version(id: string, version: number): Promise<PassportVersion>;
    /** Resolve a locked version into provider-specific conditioning (no generation). */
    resolve(id: string, input: ResolveInput): Promise<ConditioningPayload>;
    /** Generate AS this passport through Relay; records signed provenance. */
    generate(id: string, input: GenerateInput): Promise<GenerationRecord>;
    /** Record a generation performed by another first-party surface, after re-verifying lock + signed settlement evidence. */
    attest(id: string, input: AttestInput): Promise<GenerationRecord>;
    generations(id: string): Promise<GenerationRecord[]>;
    /** The C2PA-aligned Content Credential manifest for one generation. */
    generationManifest(id: string, generationId: string): Promise<Record<string, unknown>>;
    registerArtifact(id: string, input: RegisterArtifactInput): Promise<TrainedArtifact>;
    artifacts(id: string): Promise<TrainedArtifact[]>;
    artifact(id: string, artifactId: string): Promise<TrainedArtifact>;
    updateArtifact(id: string, artifactId: string, input: UpdateArtifactInput): Promise<TrainedArtifact>;
    revokeArtifact(id: string, artifactId: string, reason?: string): Promise<TrainedArtifact>;
    healthy(): Promise<boolean>;
    private request;
}

// Compatibility data model for stored supervision preferences; no Web settings controller.
export type SuperagentMode = "off" | "observe" | "coordinate";
export interface PatternSource {
  revision: string;
  profile: string;
  files: Record<string, string>;
}
export interface SuperagentProject {
  profile: string;
  coordinator: string;
  preset: "astra-6-3-medium" | "fable-max";
  mode: SuperagentMode;
  max_followups: number;
  learning: boolean;
}
export interface Participation {
  project: string;
  mode: SuperagentMode | null;
  mandate: string;
}
export interface SuperagentConfig {
  sources: PatternSource[];
  projects: Record<string, SuperagentProject>;
  sessions: Record<string, Participation>;
}
/** Display-only discovery; the Controller owns strict TOML parsing/validation. */
export function sourceProfileId(source: PatternSource): string | undefined {
  return source.files[source.profile]
    ?.split("\n+++\n")[0]
    ?.match(/^id\s*=\s*"([A-Za-z0-9_.-]+)"\s*$/m)?.[1];
}

export function parsePatternBundle(text: string): PatternSource[] {
  if (new TextEncoder().encode(text).length > 800_000) {
    throw new Error("Pattern bundle is too large.");
  }
  const sources: unknown = JSON.parse(text);
  if (
    !Array.isArray(sources) ||
    sources.length > 32 ||
    sources.some(
      (source) =>
        !source ||
        typeof source.profile !== "string" ||
        typeof source.revision !== "string" ||
        !source.files ||
        typeof source.files !== "object" ||
        Array.isArray(source.files) ||
        Object.values(source.files).some((text) => typeof text !== "string") ||
        !sourceProfileId(source),
    )
  )
    throw new Error("Choose a valid pattern source bundle.");
  return sources;
}

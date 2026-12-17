import { apiFetchText } from "./httpClient";

/** The server's own explanation of a refused request, when it gave one. */
export async function responseFailure(response: Response): Promise<Error> {
  const text = (await apiFetchText(response)).trim();
  try {
    const { error } = JSON.parse(text) as { error?: { message?: string } };
    if (error?.message) return new Error(error.message);
  } catch (cause) {
    return new Error(text || `Request failed (${response.status})`, { cause });
  }
  return new Error(text || `Request failed (${response.status})`);
}

import { apiFetchText } from "./httpClient";

/** A refused request, with its HTTP status. */
export class ResponseError extends Error {
  constructor(
    message: string,
    readonly status: number,
    options?: ErrorOptions,
  ) {
    super(message, options);
  }
}

/** The server's own explanation of a refused request, when it gave one. */
export async function responseFailure(response: Response): Promise<ResponseError> {
  const text = (await apiFetchText(response)).trim();
  try {
    const { error } = JSON.parse(text) as { error?: { message?: string } };
    if (error?.message) return new ResponseError(error.message, response.status);
  } catch (cause) {
    return new ResponseError(text || `Request failed (${response.status})`, response.status, {
      cause,
    });
  }
  return new ResponseError(text || `Request failed (${response.status})`, response.status);
}

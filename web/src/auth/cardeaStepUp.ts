import {
  needsBrowserForCardeaPasskey,
  prepareCardeaPasskeyRequestOptions,
  serializeCardeaPasskeyAssertion,
  type SerializedCardeaPasskeyRequestOptions,
} from "./cardeaPasskey";

export type StepUpChallenge = {
  challenge: string;
  publicKey: SerializedCardeaPasskeyRequestOptions;
};

/** Send one edit and, when the server asks, confirm it with a fresh passkey. */
export async function confirmEdit<T extends object, C extends StepUpChallenge = StepUpChallenge>(
  send: (step: unknown, challenge?: C) => Promise<T | C>,
): Promise<T> {
  const plan = await send({ action: "begin" });
  if (!("publicKey" in plan)) return plan;
  const challenge = plan as C;
  if (needsBrowserForCardeaPasskey())
    throw new Error("This app cannot use your Cardea passkey. Open Matrix in a browser to confirm.");
  const credential = await navigator.credentials.get({
    publicKey: prepareCardeaPasskeyRequestOptions(challenge.publicKey),
  });
  if (!(credential instanceof PublicKeyCredential)) throw new Error("Confirmation cancelled");
  const result = await send(
    {
      action: "confirm",
      challenge: challenge.challenge,
      assertion: serializeCardeaPasskeyAssertion(credential),
    },
    challenge,
  );
  if ("publicKey" in result) throw new Error("Confirmation expired");
  return result as T;
}

/**
 * What a spec may do to the running app. Every control acts through the
 * protocol events a real Matrix server would send. Kept free of app imports:
 * the specs run in Node, the implementation (`controls.ts`) in the page.
 */
export interface Controls {
  /** Drop the socket and refuse new ones until `connect`. */
  disconnect(): void;
  connect(): void;
  /** A gated tool call waits for the user's decision in the open session. */
  approval(): void;
  /** The agent asks the user something in the open session. */
  question(): void;
  /** Another request takes the place of the approval on screen. */
  approvalReplaced(): void;
  /** The agent wants to call another agent. */
  callApproval(): void;
  /** A task the open session started asks for permission. */
  delegatedApproval(): void;
  /** A gated tool call waits in a session that is not open. */
  approvalElsewhere(): void;
  /** Every answer that reached the server, as `<session>:<answer>`. */
  answers(): readonly string[];
  /** The server refused something: a transient notice. */
  toast(message: string): void;
  /** The open session's Machine leaves; the Controller stays. */
  machineOffline(): void;
  queue(count: number): void;
  /** A prompt of the open session waits: for its turn to start, or because a
   * person must look after the account. `null` ends the wait and sends it. */
  accountWait(what: "start_turn" | "hold" | null): void;
  drafts(count: number): void;
  plan(count: number): void;
  toolCall(): void;
  runState(state: "idle" | "running" | "error" | "interrupted"): void;
  /** One streamed piece of a reply in the open session. */
  stream(text: string): void;
  /** This many agents work for the open session and report their next step. */
  agents(count: number, revision: number): void;
  endTurn(): void;
  /** Change a session as another device or its agent would. */
  session(id: string, patch: Record<string, unknown>): void;
  /** Another device moved these sessions to the top. */
  order(ids: string[]): void;
  /** Another device created a session. */
  addSession(id: string, title: string): void;
}

/** Set with an init script before the bundle runs. */
export interface Boot {
  readonly scenario?: string;
  /** Refuse the socket until `Controls.connect`, to watch a load finish. */
  readonly offline?: boolean;
  /** Open a sleeping session nobody has written to yet. */
  readonly unstarted?: boolean;
}

/** The page of the new service: the same bundle behind the client adapter. */
export interface NewServiceBoot {
  /** The service offers model and effort, uploads and Steer. */
  readonly offers?: boolean;
  /** Nobody is signed in. */
  readonly signedOut?: boolean;
  /** The list of sessions never comes. */
  readonly silent?: boolean;
  /** A turn runs in the open session. */
  readonly running?: boolean;
  /** Prompts that wait in the open session. */
  readonly queued?: number;
  /** No answer comes back when the page asks for push. */
  readonly pushLost?: boolean;
  /** The accounts have stored quota readings. */
  readonly quota?: boolean;
  /** The Google reading is of yesterday and its five-hour window has ended. */
  readonly quotaOld?: boolean;
  /** The worker of the open session sleeps, and a prompt waits for its start. */
  readonly waking?: "starting" | "refused";
  /** Each session names its account. The list of accounts can lack some of them. */
  readonly accounts?: { readonly names?: Readonly<Record<string, string>>; readonly gone?: readonly string[] };
  /** Milliseconds until the answer to a path arrives. */
  readonly late?: Readonly<Record<string, number>>;
}

export interface NewServiceControls {
  /** The sign-in ends on the service, and the live line with it. */
  signOut(): void;
  /** Everything that left the page, as `<method> <path> <command>`. */
  requests(): readonly string[];
  /** The bodies of the commands that change something. */
  commands(): readonly Record<string, unknown>[];
  /** Take the next command of this kind, but lose its answer. */
  loseNext(tag: string): void;
  /** The worker takes this prompt out of the queue, unannounced. */
  dispatch(prompt: string): void;
}

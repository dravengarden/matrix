import type { AvailableCommand } from "../protocol";

/** What the new Matrix says about one session, beside the fields of every row. */
export interface ServiceRow {
  next_options?: boolean;
  /** The title alone, where the shown one also names the state of a call. */
  next_title?: string;
  /** Muted for every device. */
  next_muted?: boolean;
  /** The access mode can be chosen. */
  next_mode?: boolean;
  /** The mode the worker still reports when it differs from the chosen one. */
  next_mode_now?: string;
  next_uploads?: boolean;
  /** Its start was refused and a person can start it again. */
  next_resume?: boolean;
  /** Its worker is dead or gone and only a person starts it again: now, after
   * the release of its account, or that is under way. */
  next_again?: "offered" | "held" | "going";
  /** Why its account is on hold, while it has a worker or something waits. */
  next_holds?: readonly string[];
  /** File names of its checkout can be searched. */
  next_files?: boolean;
  /** Directories and files of its checkout can be read. */
  next_tree?: boolean;
  /** The part of the repository its checkout is, when it is not all of it. */
  next_folder?: string;
  /** What its checkout changed can be read. */
  next_changes?: boolean;
  /** The calls it made can be read. */
  next_calls?: boolean;
  /** The commands of its worker, or why there are none now. */
  next_commands?: readonly AvailableCommand[] | string;
  /** Its worker can compact and it can be cleared, or why not now. */
  next_compact?: boolean | string;
  next_clear?: boolean | string;
  /** Why this session cannot be forked. */
  next_fork?: string;
  next_steer_prompt?: string;
  /** The whole editable order, and the rows whose text must stay as it is. */
  next_queue?: { readonly prompts: readonly string[]; readonly fixed: readonly string[] };
}

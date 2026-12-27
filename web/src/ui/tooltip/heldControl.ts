import { createContext } from "react";

/** True inside a control that another layer holds and explains. Its own hint
 * stays closed, so only the reason is shown. */
export const HeldControl = createContext(false);

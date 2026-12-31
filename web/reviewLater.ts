// The Review page waits beside the conversation. It is read after it, or when
// somebody turns to it. Until then it says that it is opening.
import { laterPart } from "./later";

export const review = laterPart(() => import("./src/mobile/review/ReviewApp"));

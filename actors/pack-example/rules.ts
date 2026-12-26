import { makeCount, Refusal, type T_State } from "./contract.generated";

export function step(state: T_State | null): T_State | Refusal {
  const count = makeCount((state?.count ?? 0) + 1);
  return count instanceof Refusal ? count : { count };
}

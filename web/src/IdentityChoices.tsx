import { MenuItem, Select, Stack } from "@mui/material";
import { identityWindows, type AboutValues, type OrderChoice } from "./aboutPreferences";

export function IdentityChoices({
  choices,
  values,
  onChange,
  disabled,
}: {
  choices: { usage_order: OrderChoice[] };
  values: AboutValues;
  disabled: boolean;
  onChange: (changes: Partial<AboutValues>) => void;
}) {
  const identities = new Map(
    choices.usage_order.flatMap((item) =>
      item.identity_id ? [[item.identity_id, item] as const] : [],
    ),
  );
  return (
    <>
      {[...identities].map(([id, item]) => {
        const name = item.identity_name ?? item.name;
        const { meter, first } = identityWindows(values, id, name);
        const meters = [
          ...new Map(
            choices.usage_order
              .filter((v) => v.identity_id === id)
              .flatMap((v) => v.groups ?? [])
              .map((g) => [g.id, g]),
          ).values(),
        ];
        const save = (next: string, order: string) =>
          onChange({
            usage_windows: [
              ...(values.usage_windows ?? []).filter((entry) => !entry.startsWith(id + "::")),
              [id, next, order, order === "W" ? "5h" : "W"].join("::"),
            ],
          });
        const visible = !values.usage_top_bar_hidden.includes(id);
        return (
          <Stack key={id} direction="row" flexWrap="wrap" gap={1}>
            <label>
              <input
                type="checkbox"
                checked={visible}
                disabled={disabled}
                onChange={() =>
                  onChange({
                    usage_top_bar_hidden: visible
                      ? [...values.usage_top_bar_hidden, id]
                      : values.usage_top_bar_hidden.filter((v) => v !== id),
                  })
                }
              />{" "}
              {name} · Status Bar
            </label>
            <Select
              size="small"
              displayEmpty
              inputProps={{ "aria-label": name + " meter" }}
              disabled={disabled || !visible}
              value={meter}
              onChange={(e) => save(e.target.value, first)}
            >
              <MenuItem value="auto">Default meter</MenuItem>
              {meters.map((m) => (
                <MenuItem key={m.id} value={m.id}>
                  {m.name}
                </MenuItem>
              ))}
            </Select>
            <Select
              size="small"
              displayEmpty
              inputProps={{ "aria-label": name + " window order" }}
              disabled={disabled || !visible}
              value={first}
              onChange={(e) => save(meter, e.target.value)}
            >
              <MenuItem value="5h">5h then weekly</MenuItem>
              <MenuItem value="W">Weekly then 5h</MenuItem>
            </Select>
          </Stack>
        );
      })}
    </>
  );
}

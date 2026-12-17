import { Box, Typography } from "@mui/material";
import type { EnvironmentRow } from "./model";

/** Changed rows show the old value struck through above the new one. */
export function EnvironmentRows({ rows }: { rows: EnvironmentRow[] }): React.JSX.Element {
  return (
    <Box
      component="dl"
      sx={{
        display: "grid",
        gridTemplateColumns: "minmax(0, 2fr) minmax(0, 3fr)",
        columnGap: 2,
        rowGap: 1,
        m: 0,
      }}
    >
      {rows.map((row) => (
        <Box key={row.label} sx={{ display: "contents" }}>
          <Typography
            component="dt"
            variant="body2"
            color="text.secondary"
            sx={{ overflowWrap: "anywhere" }}
          >
            {row.label}
          </Typography>
          <Box component="dd" sx={{ m: 0, minWidth: 0 }}>
            {row.changed && (
              <Typography
                component="del"
                variant="body2"
                color="text.secondary"
                sx={{ display: "block", overflowWrap: "anywhere" }}
              >
                {row.before ?? <em>Not set</em>}
              </Typography>
            )}
            <Typography
              component={row.changed ? "ins" : "span"}
              variant="body2"
              sx={{
                display: "block",
                overflowWrap: "anywhere",
                whiteSpace: "pre-wrap",
                textDecoration: "none",
                fontWeight: row.changed ? 700 : 400,
              }}
            >
              {row.after ?? <em>Not set</em>}
            </Typography>
          </Box>
        </Box>
      ))}
    </Box>
  );
}

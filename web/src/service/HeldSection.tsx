import { Box, Typography } from "@mui/material";
import type { ReactNode } from "react";

/** The place of a section whose content the service cannot tell yet. */
export function HeldSection({ title, reason }: { title: ReactNode; reason: string }): React.JSX.Element {
  return (
    <Box data-service-later={reason} sx={{ py: 0.75 }}>
      {title}
      <Typography variant="caption" color="text.secondary" sx={{ display: "block", opacity: 0.7 }}>
        {reason}
      </Typography>
    </Box>
  );
}

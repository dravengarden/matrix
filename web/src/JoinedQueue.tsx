import { Box, Typography } from "@mui/material";
import type { QueuedMessage } from "./store/types";

const delivery = {
  committing: "Saving on this device",
  pending: "Waiting for connection",
  sending: "Waiting for confirmation",
  failed: "Delivery unconfirmed",
};

/** Until queue mutations are supported, expose the full text without edit gestures. */
export function JoinedQueue({ items }: { items: readonly QueuedMessage[] }) {
  if (!items.length) return null;
  return (
    <Box aria-label="Queued messages" role="region" sx={{ maxHeight: "20vh", overflow: "auto", px: 1 }}>
      <Typography variant="caption" color="text.secondary">Messages ({items.length})</Typography>
      {items.map((item) => (
        <Box key={item.id} sx={{ overflowWrap: "anywhere" }}>
          <Typography variant="caption" color={item.failure ? "error" : "text.secondary"}>
            {item.failure || (item.status ? delivery[item.status] : "Queued")}
          </Typography>
          <Typography variant="body2" sx={{ whiteSpace: "pre-wrap" }}>{item.text}</Typography>
        </Box>
      ))}
    </Box>
  );
}

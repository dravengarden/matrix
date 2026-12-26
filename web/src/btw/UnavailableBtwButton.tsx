import { QuestionAnswerOutlined } from "@mui/icons-material";
import { Button, ClickAwayListener, IconButton, Tooltip } from "@mui/material";
import { useState } from "react";
import { BTW_TITLE } from "./BtwContent";

const reason = "Side questions don’t work with a remote workspace.";

/** Keep the explanation reachable by keyboard and by a single tap. */
export function UnavailableBtwButton({ mobile = false }: { mobile?: boolean }) {
  const [open, setOpen] = useState(false);
  const explain = {
    "aria-disabled": true,
    "aria-description": reason,
    onClick: () => setOpen(true),
  };
  return (
    <ClickAwayListener onClickAway={() => setOpen(false)}>
      <Tooltip
        describeChild
        title={reason}
        open={open}
        onOpen={() => setOpen(true)}
        onClose={() => setOpen(false)}
        disableTouchListener
      >
        {mobile ? (
          <IconButton
            {...explain}
            aria-label={BTW_TITLE}
            sx={{ width: 44, height: 44, flexShrink: 0, color: "text.disabled" }}
          >
            <QuestionAnswerOutlined fontSize="small" />
          </IconButton>
        ) : (
          <Button
            {...explain}
            size="small"
            sx={{ color: "text.disabled", minWidth: 0, whiteSpace: "nowrap" }}
          >
            {BTW_TITLE}
          </Button>
        )}
      </Tooltip>
    </ClickAwayListener>
  );
}

import { useState } from "react";
import {
  Accordion,
  AccordionDetails,
  AccordionSummary,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogContentText,
  DialogTitle,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableContainer,
  TableHead,
  TableRow,
  TextField,
  Typography,
} from "@mui/material";
import ExpandMore from "@mui/icons-material/ExpandMore";
import { type BattleEntry, type Collection } from "../../infrastructure/last-battle";

export function BattleLibrary({
  onSave,
  onLoad,
  canSave,
  saved,
  history,
}: {
  onSave: (name: string) => Promise<boolean>;
  onLoad: (entry: BattleEntry) => void;
  canSave: boolean;
  saved: BattleEntry[];
  history: BattleEntry[];
}) {
  const [name, setName] = useState("");
  const [pending, setPending] = useState<BattleEntry>();
  const duplicate = saved.some((row) => row.name.toLowerCase() === name.trim().toLowerCase());
  function list(collection: Collection, rows: BattleEntry[]) {
    const history = collection === "history";
    return (
      <Accordion disableGutters>
        <AccordionSummary expandIcon={<ExpandMore />}>
          <Typography component="h3">
            {history ? "Battle history" : "Saved battles"} ({rows.length})
          </Typography>
        </AccordionSummary>
        <AccordionDetails>
          {rows.length ? (
            <TableContainer>
              <Table size="small">
                <TableHead>
                  <TableRow>
                    {[history ? "Started" : "Name", "Map", "Players", "Bots", "Actions"].map(
                      (label) => (
                        <TableCell key={label}>{label}</TableCell>
                      ),
                    )}
                  </TableRow>
                </TableHead>
                <TableBody>
                  {rows.map((entry, index) => (
                    <TableRow key={index}>
                      <TableCell>{entry.name}</TableCell>
                      <TableCell>{entry.mapName}</TableCell>
                      <TableCell>{entry.setup.players?.length ?? 0}</TableCell>
                      <TableCell>{entry.setup.bots.length}</TableCell>
                      <TableCell>
                        <Button aria-label={`Load ${entry.name}`} onClick={() => setPending(entry)}>
                          Load
                        </Button>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </TableContainer>
          ) : (
            <Typography color="text.secondary">
              {history ? "Your last 30 started battles appear here." : "No saved battles yet."}
            </Typography>
          )}
        </AccordionDetails>
      </Accordion>
    );
  }
  return (
    <Stack spacing={1}>
      <Stack direction={{ xs: "column", sm: "row" }} alignItems="start" spacing={1}>
        <TextField
          size="small"
          label="Setup name"
          value={name}
          onChange={(event) => setName(event.target.value)}
          error={duplicate}
          helperText={duplicate ? "Choose a unique name." : undefined}
        />
        <Button
          variant="outlined"
          disabled={!canSave || !name.trim() || duplicate}
          onClick={async () => {
            if (await onSave(name.trim())) setName("");
          }}
        >
          Save setup
        </Button>
      </Stack>
      {list("saved", saved)}
      {list("history", history)}
      <Dialog
        open={Boolean(pending)}
        onClose={() => setPending(undefined)}
        aria-labelledby="load-battle-title"
      >
        <DialogTitle id="load-battle-title">Load {pending?.name}?</DialogTitle>
        <DialogContent>
          <DialogContentText>
            Loading this battle replaces the current setup. Any unsaved changes will be lost.
          </DialogContentText>
        </DialogContent>
        <DialogActions>
          <Button autoFocus onClick={() => setPending(undefined)}>
            Cancel
          </Button>
          <Button
            variant="contained"
            onClick={() => {
              if (pending) onLoad(pending);
              setPending(undefined);
            }}
          >
            Load battle
          </Button>
        </DialogActions>
      </Dialog>
    </Stack>
  );
}

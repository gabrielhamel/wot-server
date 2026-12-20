import { useState } from "react";
import {
  Accordion,
  AccordionDetails,
  AccordionSummary,
  Alert,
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
import {
  battlePageSize,
  type BattleCollection,
  type BattleSummary,
} from "../../application/battle-contracts";
import type { BattleCollectionView } from "./use-battle-collection";

export type BattleSelection = { collection: BattleCollection; entry: BattleSummary };

export function entryName(entry: BattleSummary) {
  return entry.name ?? new Date(entry.created_at).toLocaleString();
}

function BattleList({
  view: { collection, result, page, load, loading, error },
  onSelect,
}: {
  view: BattleCollectionView;
  onSelect: (selection: BattleSelection) => void;
}) {
  const history = collection === "history";
  const title = history ? "Battle history" : "Saved battles";
  const pages = result ? Math.ceil(result.total / battlePageSize) : 0;
  return (
    <Stack spacing={1}>
      {error && (
        <Alert
          severity="error"
          action={
            <Button
              onClick={() => void load(error.page)}
              aria-label={`Retry ${title.toLowerCase()}`}
            >
              Retry
            </Button>
          }
        >
          {title} could not be loaded. {error.message}
        </Alert>
      )}
      <Accordion disableGutters disabled={!result}>
        <AccordionSummary expandIcon={<ExpandMore />}>
          <Typography component="h3">
            {title}
            {result && ` (${result.total})`}
          </Typography>
        </AccordionSummary>
        <AccordionDetails aria-busy={loading}>
          {result?.data.length ? (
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
                  {result.data.map((entry) => (
                    <TableRow key={entry.id}>
                      <TableCell>{entryName(entry)}</TableCell>
                      <TableCell>{entry.map_name}</TableCell>
                      <TableCell>{entry.player_count}</TableCell>
                      <TableCell>{entry.bot_count}</TableCell>
                      <TableCell>
                        <Button
                          aria-label={`Load ${entryName(entry)}`}
                          onClick={() => onSelect({ collection, entry })}
                        >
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
              {history ? "Battles you start appear here." : "No saved battles yet."}
            </Typography>
          )}
          {pages > 1 && (
            <Stack direction="row" spacing={2} alignItems="center" justifyContent="flex-end">
              <Button
                aria-label={`Previous ${title.toLowerCase()} page`}
                disabled={loading || page === 1}
                onClick={() => void load(page - 1)}
              >
                Previous
              </Button>
              <Typography variant="body2">
                Page {page} of {pages}
              </Typography>
              <Button
                aria-label={`Next ${title.toLowerCase()} page`}
                disabled={loading || page === pages}
                onClick={() => void load(page + 1)}
              >
                Next
              </Button>
            </Stack>
          )}
        </AccordionDetails>
      </Accordion>
    </Stack>
  );
}

export function BattleLibrary({
  onSave,
  onLoad,
  canSave,
  saved,
  history,
}: {
  onSave: (name: string) => Promise<boolean>;
  onLoad: (selection: BattleSelection) => void;
  canSave: boolean;
  saved: BattleCollectionView;
  history: BattleCollectionView;
}) {
  const [name, setName] = useState("");
  const [pending, setPending] = useState<BattleSelection>();
  const duplicate = saved.result?.data.some(
    (row) => row.name?.toLowerCase() === name.trim().toLowerCase(),
  );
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
      <BattleList view={saved} onSelect={setPending} />
      <BattleList view={history} onSelect={setPending} />
      <Dialog
        open={Boolean(pending)}
        onClose={() => setPending(undefined)}
        aria-labelledby="load-battle-title"
      >
        <DialogTitle id="load-battle-title">
          Load {pending && entryName(pending.entry)}?
        </DialogTitle>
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

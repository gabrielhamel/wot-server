import ExpandMoreIcon from "@mui/icons-material/ExpandMore";
import {
  Accordion,
  AccordionDetails,
  AccordionSummary,
  Box,
  FormControlLabel,
  MenuItem,
  Stack,
  Switch,
  TextField,
  Typography,
} from "@mui/material";
import { useId } from "react";
import type { BattleParameterDefinition } from "../../application/battle-contracts";

export type BattleParameterField = BattleParameterDefinition & {
  value: string;
  invalid: boolean;
  serverError?: string;
};

export function BattleParameterEditor({
  expanded,
  onToggle,
  fields,
  onChange,
}: {
  expanded: boolean;
  onToggle: (expanded: boolean) => void;
  fields: BattleParameterField[];
  onChange: (key: string, value: string) => void;
}) {
  const id = useId();
  const groups = new Map<string, BattleParameterField[]>();
  for (const field of fields) {
    const group = groups.get(field.group);
    if (group) group.push(field);
    else groups.set(field.group, [field]);
  }

  return (
    <Accordion
      expanded={expanded}
      onChange={(_, open) => onToggle(open)}
      variant="outlined"
      slotProps={{ transition: { unmountOnExit: true } }}
    >
      <AccordionSummary id={id} aria-controls={`${id}-fields`} expandIcon={<ExpandMoreIcon />}>
        <Typography component="span" variant="subtitle1">
          Battle parameters
        </Typography>
      </AccordionSummary>
      <AccordionDetails>
        <Stack spacing={3}>
          {Array.from(groups, ([group, entries]) => (
            <Stack key={group} spacing={1}>
              <Typography component="h3" variant="subtitle1">
                {group}
              </Typography>
              <Box
                sx={{
                  display: "grid",
                  gap: 2,
                  gridTemplateColumns: { xs: "minmax(0, 1fr)", md: "repeat(2, minmax(0, 1fr))" },
                  pt: 1,
                }}
              >
                {entries.map((field) => {
                  const { key, label, min, max, integer, value, invalid, serverError } = field;
                  if (field.control === "switch") {
                    return (
                      <FormControlLabel
                        key={key}
                        label={label}
                        control={
                          <Switch
                            checked={value === "1"}
                            onChange={(_, checked) => onChange(key, checked ? "1" : "0")}
                            slotProps={{
                              input: {
                                role: "switch",
                                "aria-invalid": Boolean(serverError),
                                "aria-description": serverError,
                              },
                            }}
                          />
                        }
                      />
                    );
                  }
                  if (field.control === "select") {
                    return (
                      <TextField
                        key={key}
                        select
                        error={Boolean(serverError)}
                        helperText={serverError}
                        label={label}
                        value={value}
                        onChange={(event) => onChange(key, event.target.value)}
                      >
                        {field.options.map((option) => (
                          <MenuItem
                            key={option.value}
                            value={String(option.value)}
                            disabled={option.disabled}
                          >
                            {option.label}
                          </MenuItem>
                        ))}
                      </TextField>
                    );
                  }
                  return (
                    <TextField
                      key={key}
                      label={label}
                      type="number"
                      value={value}
                      error={invalid || Boolean(serverError)}
                      helperText={
                        serverError ??
                        (invalid
                          ? `Enter ${integer ? "a whole number" : "a number"} from ${min} to ${max}.`
                          : undefined)
                      }
                      slotProps={{ htmlInput: { min, max, step: integer ? 1 : "any" } }}
                      onChange={(event) => onChange(key, event.target.value)}
                    />
                  );
                })}
              </Box>
            </Stack>
          ))}
        </Stack>
      </AccordionDetails>
    </Accordion>
  );
}

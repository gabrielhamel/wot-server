import {
  Alert,
  Autocomplete,
  Box,
  Button,
  CircularProgress,
  Paper,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { Title } from "react-admin";
import type {
  AdminBattleSetup,
  BattleOptions,
  BotConnectorChoice,
  CatalogVehicle,
  CustomBattleLoadout,
} from "../../application/admin-contracts";
import { getBattleOptions, getBotConnectors, startBattle } from "../../infrastructure/admin-api";
import { errorMessage } from "../../../../shared-infrastructure/src/infrastructure/web/http";
import { restoreLastBattle, saveLastBattle } from "./last-battle";
import { BattleParameterEditor } from "./battle-parameters";
import { ChoiceSelect } from "./battle-select";
import { BattleLoadoutConfiguration } from "./battle-loadout-configuration";

const TEAM_OPTIONS = [
  { id: 1, name: "Team 1" },
  { id: 2, name: "Team 2" },
];

const OBSERVER = 0;
type Player = {
  account_id: number;
  team: number;
  vehicle: number | "";
  vehicleSource: "owned" | "custom";
  customLoadout: CustomBattleLoadout;
  ownedEdits: Record<number, CustomBattleLoadout>;
};
type Bot = AdminBattleSetup["bots"][number] & { key: number };
type ConfigureTarget = { kind: "owned" | "custom" | "bot"; id: number };

function RosterCard({
  title,
  children,
  remove,
}: {
  title: string;
  children: ReactNode;
  remove: () => void;
}) {
  return (
    <Paper component="section" variant="outlined" sx={{ p: 2 }}>
      <Stack spacing={2}>
        <Stack direction="row" justifyContent="space-between" alignItems="center">
          <Typography component="h3" variant="h6">
            {title}
          </Typography>
          <Button aria-label={`Remove ${title}`} onClick={remove}>
            Remove
          </Button>
        </Stack>
        {children}
      </Stack>
    </Paper>
  );
}

function CatalogVehiclePicker({
  label,
  vehicles,
  vehicle,
  disabled,
  onChange,
}: {
  label: string;
  vehicles: CatalogVehicle[];
  vehicle: number;
  disabled?: boolean;
  onChange: (id: number | undefined) => void;
}) {
  return (
    <Autocomplete<CatalogVehicle>
      fullWidth
      disabled={disabled}
      value={vehicles.find(({ id }) => id === vehicle) ?? null}
      options={vehicles}
      getOptionLabel={({ name }) => name}
      getOptionKey={({ id }) => id}
      isOptionEqualToValue={(option, value) => option.id === value.id}
      onChange={(_, value) => onChange(value?.id)}
      renderInput={(params) => <TextField {...params} margin="none" label={label} />}
    />
  );
}

function emptyLoadout(vehicle = 0): CustomBattleLoadout {
  return { vehicle, equipment: [], consumables: [], crew_perks: [] };
}

function isReady(
  options: BattleOptions,
  map: number | "",
  players: Player[],
  bots: Bot[],
  connectors: BotConnectorChoice[],
) {
  const hasCatalogVehicle = ({ vehicle }: CustomBattleLoadout) =>
    options.custom_vehicles.some(({ id }) => id === vehicle);
  return (
    options.maps.some(({ id }) => id === map) &&
    players.length > 0 &&
    players.length + bots.length <= options.limits.max_entrants &&
    players.every((player) => {
      const available = options.players.find(({ id }) => id === player.account_id);
      if (!available || available.unavailable_reason) return false;
      if (player.vehicleSource === "custom") return hasCatalogVehicle(player.customLoadout);
      if (player.vehicle === OBSERVER) return options.observer_available;
      return available.vehicles.some(
        ({ id, unavailable_reason }) => id === player.vehicle && !unavailable_reason,
      );
    }) &&
    bots.every(
      ({ behavior, connector_id, loadout }) =>
        hasCatalogVehicle(loadout) &&
        (behavior === "stationary" || connectors.some(({ id }) => id === connector_id)),
    ) &&
    [1, 2].every(
      (team) =>
        players.some(
          (player) =>
            player.team === team &&
            (player.vehicleSource === "custom" ||
              (player.vehicle !== OBSERVER && player.vehicle !== "")),
        ) || bots.some((bot) => bot.team === team),
    )
  );
}

export function BattleSetup() {
  const [options, setOptions] = useState<BattleOptions>();
  const [connectors, setConnectors] = useState<BotConnectorChoice[]>([]);
  const [map, setMap] = useState<number | "">("");
  const [duration, setDuration] = useState("");
  const [parameterDrafts, setParameterDrafts] = useState<Record<string, string>>({});
  const [players, setPlayers] = useState<Player[]>([]);
  const [playerSearch, setPlayerSearch] = useState("");
  const [bots, setBots] = useState<Bot[]>([]);
  const [configuring, setConfiguring] = useState<ConfigureTarget>();
  const [attempt, setAttempt] = useState(0);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [receipt, setReceipt] = useState<{ joined: number; requested: number }>();
  const nextBot = useRef(0);

  const initialized = useRef(false);
  const [expanded, setExpanded] = useState(false);
  const [source, setSource] = useState<"initial" | "restored" | "modified" | "reset" | "saved">(
    "initial",
  );
  const [warnings, setWarnings] = useState<string[]>([]);

  function markEdited() {
    setSource((previous) =>
      previous === "restored" || previous === "saved" || previous === "modified"
        ? "modified"
        : "initial",
    );
  }

  function reset() {
    setMap("");
    setDuration(options ? String(options.limits.default_duration_seconds / 60) : "");
    setParameterDrafts({});
    setPlayers([]);
    setPlayerSearch("");
    setBots([]);
    setConfiguring(undefined);
    setReceipt(undefined);
    setError("");
    setWarnings([]);
    setSource("reset");
  }

  useEffect(() => {
    const controller = new AbortController();
    getBattleOptions(controller.signal).then(
      async (data) => {
        if (controller.signal.aborted) return;
        if (!initialized.current) {
          const saved = await restoreLastBattle(data, controller.signal);
          if (controller.signal.aborted) return;
          initialized.current = true;
          setDuration(saved?.duration ?? String(data.limits.default_duration_seconds / 60));
          if (saved) {
            setMap(saved.map);
            setParameterDrafts(saved.parameters);
            setBots(saved.bots.map((bot) => ({ ...bot, key: ++nextBot.current })));
            setWarnings(saved.warnings);
            setSource("restored");
          }
        }
        if (controller.signal.aborted) return;
        setOptions(data);
        setConnectors(data.bot_connectors);
        setLoading(false);
      },
      (failure) => {
        if (controller.signal.aborted) return;
        setError(errorMessage(failure, "Could not load battle options."));
        setLoading(false);
      },
    );
    return () => controller.abort();
  }, [attempt]);

  const hasBots = bots.length > 0;
  useEffect(() => {
    if (!hasBots) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    const poll = () => {
      void getBotConnectors(controller.signal)
        .then(
          (choices) => {
            if (!controller.signal.aborted) setConnectors(choices);
          },
          () => {
            // Keep the last list during a transient request failure. Launch revalidates it.
          },
        )
        .finally(() => {
          if (!controller.signal.aborted) timer = setTimeout(poll, 3000);
        });
    };
    poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [hasBots]);

  function refresh() {
    setError("");
    setLoading(true);
    setAttempt((value) => value + 1);
  }

  function updatePlayer(id: number, edit: Partial<Player>) {
    setPlayers((roster) =>
      roster.map((player) => (player.account_id === id ? { ...player, ...edit } : player)),
    );
  }

  function updateBot(key: number, edit: Partial<Bot>) {
    markEdited();
    setBots((roster) => roster.map((bot) => (bot.key === key ? { ...bot, ...edit } : bot)));
  }

  const parameterFields = (options?.parameters ?? []).map((definition) => {
    const value = parameterDrafts[definition.key] ?? String(definition.default);
    const number = Number(value);
    const invalid =
      value === "" ||
      !Number.isFinite(number) ||
      number < definition.min ||
      number > definition.max ||
      (definition.integer && !Number.isInteger(number));
    return { ...definition, value, invalid };
  });
  const limits = options?.limits;
  const durationSeconds = Number(duration) * 60;
  const validDuration =
    limits !== undefined &&
    duration !== "" &&
    Number.isSafeInteger(durationSeconds) &&
    durationSeconds >= limits.min_duration_seconds &&
    durationSeconds <= limits.max_duration_seconds &&
    (durationSeconds - limits.min_duration_seconds) % limits.duration_step_seconds === 0;
  const canLaunch =
    map !== "" &&
    validDuration &&
    !parameterFields.some(({ invalid }) => invalid) &&
    !saving &&
    !loading &&
    options !== undefined &&
    isReady(options, map, players, bots, connectors);

  async function launch() {
    if (!canLaunch) return;
    setSaving(true);
    setError("");
    setReceipt(undefined);
    try {
      const parameters = Object.fromEntries(
        parameterFields
          .filter((field) => Number(field.value) !== field.default)
          .map(({ key, value }) => [key, Number(value)]),
      );
      const roster: AdminBattleSetup["players"] = players.map(
        ({ account_id, team, vehicle, vehicleSource, customLoadout, ownedEdits }) => ({
          account_id,
          team,
          inventory_id: vehicleSource === "custom" || vehicle === OBSERVER ? null : Number(vehicle),
          loadout: vehicleSource === "custom" ? customLoadout : undefined,
          owned_overrides:
            vehicleSource === "owned" && vehicle !== "" && vehicle !== OBSERVER
              ? ownedEdits[vehicle]
              : undefined,
        }),
      );
      const setup = {
        arena_type: map,
        duration_seconds: durationSeconds,
        parameters,
        bots: bots.map(({ team, behavior, connector_id, loadout }) => ({
          team,
          behavior,
          connector_id,
          loadout,
        })),
      };
      const started = await startBattle({ ...setup, players: roster });
      if (saveLastBattle(setup)) {
        setSource("saved");
        setWarnings([]);
      } else {
        setSource("initial");
        setWarnings(["The battle started, but this browser could not save its settings."]);
      }
      setReceipt({ joined: started.players_handed_off, requested: players.length });
      setPlayers([]);
      refresh();
    } catch (failure) {
      setError(errorMessage(failure, "The battle could not be started."));
    } finally {
      setSaving(false);
    }
  }

  const selectedBotIndex =
    configuring?.kind === "bot" ? bots.findIndex(({ key }) => key === configuring.id) : -1;
  const selectedPlayer =
    configuring && configuring.kind !== "bot"
      ? players.find(({ account_id }) => account_id === configuring.id)
      : undefined;
  const ownedVehicle =
    configuring?.kind === "owned" &&
    selectedPlayer &&
    selectedPlayer.vehicle !== "" &&
    selectedPlayer.vehicle !== OBSERVER
      ? { account: selectedPlayer.account_id, inventory: selectedPlayer.vehicle }
      : undefined;
  const catalogLoadout =
    configuring?.kind === "custom"
      ? selectedPlayer?.customLoadout
      : bots[selectedBotIndex]?.loadout;
  const selectedLoadout = ownedVehicle
    ? selectedPlayer?.ownedEdits[ownedVehicle.inventory]
    : catalogLoadout;
  const selectedName = selectedPlayer
    ? (options?.players.find(({ id }) => id === selectedPlayer.account_id)?.name ?? "Player tank")
    : `Bot ${selectedBotIndex + 1}`;
  const status = {
    initial: "",
    restored: "Loaded from your last launched battle",
    modified: "Changes will be saved when your next battle starts successfully.",
    reset: "Battle setup reset to defaults.",
    saved: "Settings saved for your next battle.",
  }[source];
  const full = limits !== undefined && players.length + bots.length >= limits.max_entrants;
  return (
    <Stack spacing={2}>
      <Title title="Start battle" />
      {error && <Alert severity="error">{error}</Alert>}
      {receipt &&
        (receipt.joined === receipt.requested ? (
          <Alert severity="success">Battle started.</Alert>
        ) : (
          <Alert severity="warning">
            Battle started. {receipt.joined} of {receipt.requested} players were sent to the arena.
          </Alert>
        ))}
      {loading && <CircularProgress size={24} aria-label="Loading battle options" />}
      {!options && !loading && <Button onClick={refresh}>Retry</Button>}
      {options && options.maps.length === 0 && (
        <Alert severity="warning">Training battles are unavailable on this server.</Alert>
      )}
      {options && limits && options.maps.length > 0 && (
        <Box
          component="fieldset"
          disabled={saving || loading}
          sx={{ m: 0, p: 0, border: 0, minWidth: 0 }}
        >
          <Stack spacing={3}>
            <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
              <ChoiceSelect
                label="Map and battle type"
                value={map}
                choices={options.maps}
                placeholder="Select a map"
                onChange={(value) => {
                  markEdited();
                  setMap(value);
                }}
              />
              <TextField
                fullWidth
                label="Battle duration (minutes)"
                type="number"
                value={duration}
                error={!validDuration}
                helperText={
                  validDuration
                    ? undefined
                    : `Enter ${limits.min_duration_seconds / 60} to ${limits.max_duration_seconds / 60} minutes in steps of ${limits.duration_step_seconds / 60}.`
                }
                slotProps={{
                  htmlInput: {
                    min: limits.min_duration_seconds / 60,
                    max: limits.max_duration_seconds / 60,
                    step: limits.duration_step_seconds / 60,
                  },
                }}
                onChange={(event) => {
                  markEdited();
                  setDuration(event.target.value);
                }}
              />
            </Stack>
            <Stack spacing={1} alignItems="start">
              {status && <Alert severity="info">{status}</Alert>}
              {warnings.map((message) => (
                <Alert key={message} severity="warning">
                  {message}
                </Alert>
              ))}
              <Button variant="outlined" onClick={reset}>
                Reset battle setup
              </Button>
            </Stack>
            <BattleParameterEditor
              fields={parameterFields}
              expanded={expanded}
              onToggle={setExpanded}
              onChange={(key, value) => {
                markEdited();
                setParameterDrafts((drafts) => ({ ...drafts, [key]: value }));
              }}
            />
            <Stack spacing={2}>
              <Stack direction="row" justifyContent="space-between" alignItems="center">
                <Typography component="h3" variant="h6">
                  Players
                </Typography>
                <Button onClick={refresh}>Refresh players</Button>
              </Stack>
              {options.players.length === 0 && (
                <Alert severity="info">
                  Players appear here when connected and available in the garage.
                </Alert>
              )}
              <Autocomplete
                disabled={full || loading || saving}
                value={null}
                inputValue={playerSearch}
                onInputChange={(_, value, reason) => {
                  if (reason === "input" || reason === "clear") setPlayerSearch(value);
                }}
                options={options.players.filter(
                  ({ id }) => !players.some(({ account_id }) => id === account_id),
                )}
                getOptionLabel={({ name, unavailable_reason }) =>
                  unavailable_reason ? `${name} · ${unavailable_reason}` : name
                }
                getOptionDisabled={({ unavailable_reason }) => Boolean(unavailable_reason)}
                getOptionKey={({ id }) => id}
                onChange={(_, player) => {
                  if (player) {
                    setPlayerSearch("");
                    setPlayers([
                      ...players,
                      {
                        account_id: player.id,
                        team: 1,
                        vehicleSource: "owned",
                        customLoadout: emptyLoadout(),
                        ownedEdits: {},
                        vehicle:
                          player.vehicles.find((vehicle) => !vehicle.unavailable_reason)?.id ?? "",
                      },
                    ]);
                  }
                }}
                renderInput={(params) => <TextField {...params} label="Add connected player" />}
              />
              {players.map((player) => {
                const available = options.players.find(({ id }) => id === player.account_id);
                const name = available?.name ?? "Unavailable player";
                const playerUnavailable =
                  available?.unavailable_reason ??
                  (available ? null : "This player is no longer available.");
                const vehicles = available?.vehicles ?? [];
                const selectingCustom = player.vehicleSource === "custom";
                const editableVehicle = selectingCustom
                  ? options.custom_vehicles.some(({ id }) => id === player.customLoadout.vehicle)
                  : vehicles.some(
                      ({ id, unavailable_reason }) => id === player.vehicle && !unavailable_reason,
                    );
                const choices = options.observer_available
                  ? [...vehicles, { id: OBSERVER, name: "Observer" }]
                  : vehicles;
                return (
                  <RosterCard
                    key={player.account_id}
                    title={name}
                    remove={() => setPlayers(players.filter((entry) => entry !== player))}
                  >
                    {playerUnavailable && <Alert severity="warning">{playerUnavailable}</Alert>}
                    <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
                      <ChoiceSelect
                        label={`Team for ${name}`}
                        value={player.team}
                        choices={TEAM_OPTIONS}
                        onChange={(team) => {
                          if (team !== "") updatePlayer(player.account_id, { team });
                        }}
                      />
                      {selectingCustom ? (
                        <CatalogVehiclePicker
                          label={`Custom vehicle for ${name}`}
                          vehicle={player.customLoadout.vehicle}
                          vehicles={options.custom_vehicles}
                          disabled={Boolean(playerUnavailable)}
                          onChange={(vehicle) =>
                            updatePlayer(player.account_id, {
                              customLoadout: emptyLoadout(vehicle),
                            })
                          }
                        />
                      ) : (
                        <ChoiceSelect
                          label={`Vehicle for ${name}`}
                          value={
                            choices.some(({ id }) => id === player.vehicle) ? player.vehicle : ""
                          }
                          choices={choices}
                          disabled={Boolean(playerUnavailable)}
                          placeholder="Select a vehicle"
                          onChange={(vehicle) => updatePlayer(player.account_id, { vehicle })}
                        />
                      )}
                    </Stack>
                    <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
                      <Button
                        aria-label={
                          selectingCustom
                            ? `Show owned tanks for ${name}`
                            : `Choose custom tank for ${name}`
                        }
                        disabled={
                          Boolean(playerUnavailable) ||
                          (!selectingCustom && options.custom_vehicles.length === 0)
                        }
                        onClick={() =>
                          updatePlayer(player.account_id, {
                            vehicleSource: selectingCustom ? "owned" : "custom",
                          })
                        }
                      >
                        {selectingCustom ? "Show owned tanks" : "Choose custom tank"}
                      </Button>
                      <Button
                        variant="outlined"
                        aria-label={`Customize tank for ${name}`}
                        disabled={Boolean(playerUnavailable) || !editableVehicle}
                        onClick={() =>
                          setConfiguring({
                            kind: selectingCustom ? "custom" : "owned",
                            id: player.account_id,
                          })
                        }
                      >
                        Customize tank
                      </Button>
                    </Stack>
                  </RosterCard>
                );
              })}
            </Stack>
            <Stack spacing={2}>
              <Stack direction="row" justifyContent="space-between" alignItems="center">
                <Typography component="h3" variant="h6">
                  Bots
                </Typography>
                <Button
                  disabled={full}
                  onClick={() => {
                    markEdited();
                    setBots([
                      ...bots,
                      {
                        key: ++nextBot.current,
                        team: 2,
                        behavior: "stationary",
                        loadout: emptyLoadout(),
                      },
                    ]);
                  }}
                >
                  Add bot
                </Button>
              </Stack>
              {bots.map(({ key, team, behavior, connector_id, loadout }, index) => {
                const value = behavior === "stationary" ? "stationary" : (connector_id ?? "");
                const unavailable =
                  behavior === "connector" && !connectors.some(({ id }) => id === value);
                return (
                  <RosterCard
                    key={key}
                    title={`Bot ${index + 1}`}
                    remove={() => {
                      markEdited();
                      setBots(bots.filter((bot) => bot.key !== key));
                    }}
                  >
                    <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
                      <ChoiceSelect
                        label={`Team for Bot ${index + 1}`}
                        value={team}
                        choices={TEAM_OPTIONS}
                        onChange={(value) => {
                          if (value !== "") updateBot(key, { team: value });
                        }}
                      />
                      <TextField
                        fullWidth
                        select
                        label={`Behavior for Bot ${index + 1}`}
                        value={value}
                        error={unavailable}
                        onChange={({ target }) => {
                          const stationary = target.value === "stationary";
                          updateBot(key, {
                            behavior: stationary ? "stationary" : "connector",
                            connector_id: stationary ? undefined : target.value,
                          });
                        }}
                        slotProps={{ select: { native: true }, inputLabel: { shrink: true } }}
                      >
                        <option value="stationary">Stationary</option>
                        {unavailable && (
                          <option value={value} disabled>
                            Connector unavailable
                          </option>
                        )}
                        {connectors.map(({ id, name }) => (
                          <option key={id} value={id}>
                            {name}
                          </option>
                        ))}
                      </TextField>
                      <CatalogVehiclePicker
                        label={`Vehicle for Bot ${index + 1}`}
                        vehicle={loadout.vehicle}
                        vehicles={options.custom_vehicles}
                        onChange={(vehicle) => updateBot(key, { loadout: emptyLoadout(vehicle) })}
                      />
                    </Stack>
                    <Button
                      variant="outlined"
                      disabled={!loadout.vehicle}
                      onClick={() => setConfiguring({ kind: "bot", id: key })}
                    >
                      Customize Bot {index + 1}
                    </Button>
                  </RosterCard>
                );
              })}
            </Stack>
            <Stack spacing={1} alignItems="start">
              <Typography variant="body2" color="text.secondary">
                Include a connected player and at least one vehicle on each team. Up to{" "}
                {limits.max_entrants} entrants.
              </Typography>
              <Button variant="contained" disabled={!canLaunch} onClick={() => void launch()}>
                {saving ? "Starting battle…" : "Start battle"}
              </Button>
            </Stack>
          </Stack>
        </Box>
      )}
      {configuring && (ownedVehicle || catalogLoadout) && (
        <BattleLoadoutConfiguration
          key={`${configuring.kind}-${configuring.id}`}
          name={selectedName}
          catalogVehicle={catalogLoadout?.vehicle}
          ownedVehicle={ownedVehicle}
          initial={selectedLoadout}
          onClose={() => setConfiguring(undefined)}
          onSave={(loadout) => {
            if (ownedVehicle && selectedPlayer) {
              updatePlayer(configuring.id, {
                ownedEdits: { ...selectedPlayer.ownedEdits, [ownedVehicle.inventory]: loadout },
              });
            } else if (configuring.kind === "custom") {
              updatePlayer(configuring.id, { customLoadout: loadout });
            } else {
              updateBot(configuring.id, { loadout });
            }
            setConfiguring(undefined);
          }}
        />
      )}
    </Stack>
  );
}

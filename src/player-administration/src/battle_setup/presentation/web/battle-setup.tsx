import type { Context } from "@opentelemetry/api";
import { webOperation } from "../../../../../shared-infrastructure/src/infrastructure/web/telemetry";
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
  BattleBotDraft,
  BattleChoice,
  BattleOptions,
  BotConnectorChoice,
  CustomBattleLoadout,
  PlayerDraft,
} from "../../application/battle-contracts";
import { findBotConnector, prepareBattleRoster } from "../../application/battle-roster";
import { restoreBattle } from "../../application/restore-battle";
import {
  getBattleLoadout,
  getBattleOptions,
  getBattleSetup,
  getBotConnectors,
  getOwnedBattleLoadout,
  saveBattleSetup,
  startBattle,
} from "../../infrastructure/battle-api";
import {
  errorMessage,
  fieldError,
} from "../../../../../shared-infrastructure/src/infrastructure/web/http";
import { BattleLibrary, type BattleSelection, entryName } from "./battle-library";
import { useBattleCollection } from "./use-battle-collection";
import { BattleParameterEditor } from "./battle-parameters";
import { ChoiceSelect } from "./battle-select";
import { BattleLoadoutConfiguration } from "./battle-loadout-configuration";

import {
  restorePlayer,
  garageChoice,
  garageSeatFromChoice,
  observerChoice,
  rosterBlockers,
} from "./battle-player-seat";

const TEAM_OPTIONS = [
  { id: 1, name: "Team 1" },
  { id: 2, name: "Team 2" },
];

type Bot = BattleBotDraft & { key: number };
type EditorRequest =
  | { kind: "open" }
  | { kind: "refresh" }
  | { kind: "load"; selection: BattleSelection };
type ConfigureTarget = { kind: "owned" | "custom" | "bot"; id: number };
const vehicleNameOrder = new Intl.Collator("en", {
  numeric: true,
  sensitivity: "base",
  ignorePunctuation: true,
});

function tacticalUnitChoices(players: PlayerDraft[], team: number): BattleChoice[] {
  const units = new Set(
    players.flatMap((player) =>
      player.team === team && player.tactical_unit !== undefined ? [player.tactical_unit] : [],
    ),
  );
  let next = 1;
  while (units.has(next)) next++;
  units.add(next);
  return [...units].sort((a, b) => a - b).map((id) => ({ id, name: `Tactical unit ${id}` }));
}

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

function BattleVehiclePicker({
  label,
  vehicles,
  vehicle,
  disabled,
  onChange,
}: {
  label: string;
  vehicles: BattleChoice[];
  vehicle: number | undefined;
  disabled?: boolean;
  onChange: (id: number | undefined) => void;
}) {
  return (
    <Autocomplete<BattleChoice>
      fullWidth
      disabled={disabled}
      value={vehicles.find(({ id }) => id === vehicle) ?? null}
      options={[...vehicles].sort((left, right) => vehicleNameOrder.compare(left.name, right.name))}
      getOptionLabel={({ name, unavailable_reason }) =>
        unavailable_reason ? `${name} · ${unavailable_reason}` : name
      }
      getOptionKey={({ id }) => id}
      isOptionEqualToValue={(option, value) => option.id === value.id}
      getOptionDisabled={({ unavailable_reason }) => Boolean(unavailable_reason)}
      onChange={(_, value) => onChange(value?.id)}
      renderInput={(params) => <TextField {...params} margin="none" label={label} />}
    />
  );
}

function emptyLoadout(vehicle = 0): CustomBattleLoadout {
  return { vehicle, equipment: [], consumables: [], crew_perks: [] };
}

export function BattleSetup() {
  const [options, setOptions] = useState<BattleOptions>();
  const [connectors, setConnectors] = useState<BotConnectorChoice[]>([]);
  const [map, setMap] = useState<number | "">("");
  const [duration, setDuration] = useState("");
  const [parameterDrafts, setParameterDrafts] = useState<Record<string, string>>({});
  const [parameterErrors, setParameterErrors] = useState<Record<string, string>>({});
  const [players, setPlayers] = useState<PlayerDraft[]>([]);
  const [playerSearch, setPlayerSearch] = useState("");
  const [bots, setBots] = useState<Bot[]>([]);
  const [configuring, setConfiguring] = useState<ConfigureTarget>();
  const [request, setRequest] = useState<EditorRequest>({ kind: "open" });
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [receipt, setReceipt] = useState<{ joined: number; requested: number }>();
  const nextBot = useRef(0);

  const saved = useBattleCollection("saved");
  const history = useBattleCollection("history");
  const loadSaved = saved.load;
  const loadHistory = history.load;
  const [notice, setNotice] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [source, setSource] = useState<"initial" | "restored" | "modified" | "reset" | "saved">(
    "initial",
  );
  const [warnings, setWarnings] = useState<string[]>([]);

  function markEdited() {
    setNotice("");
    setSource((previous) =>
      previous === "restored" || previous === "saved" || previous === "modified"
        ? "modified"
        : "initial",
    );
  }

  function reset() {
    setNotice("");
    setMap("");
    setDuration(options ? String(options.limits.default_duration_seconds / 60) : "");
    setParameterDrafts({});
    setParameterErrors({});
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
    const { signal } = controller;
    const updateOptions = (data: BattleOptions) => {
      if (signal.aborted) return;
      setOptions(data);
      setConnectors(data.bot_connectors);
    };
    const load = async (parent: Context) => {
      const [data, recent] = await Promise.all([
        getBattleOptions(signal, parent),
        request.kind === "open" ? loadHistory(1, parent) : undefined,
        request.kind === "open" ? loadSaved(1, parent) : undefined,
      ]);
      if (signal.aborted) return;
      const entry = request.kind === "load" ? request.selection.entry : recent?.data[0];
      if (request.kind === "open") setDuration(String(data.limits.default_duration_seconds / 60));
      try {
        if (!entry) return;
        const setup = await getBattleSetup(
          request.kind === "load" ? request.selection.collection : "history",
          entry.id,
          signal,
          parent,
        );
        const restored = await restoreBattle(data, setup, (vehicle) =>
          getBattleLoadout(vehicle, signal, parent),
        );
        if (signal.aborted) return;
        setDuration(restored.duration);
        setPlayers(restored.players.map(restorePlayer));
        setConfiguring(undefined);
        setReceipt(undefined);
        setPlayerSearch("");
        setNotice(request.kind === "load" ? `Loaded ${entryName(entry)}.` : "");
        setMap(restored.map);
        setParameterDrafts(restored.parameters);
        setParameterErrors({});
        setBots(restored.bots.map((bot) => ({ ...bot, key: ++nextBot.current })));
        setWarnings(restored.warnings);
        setSource(request.kind === "load" ? "initial" : "restored");
      } finally {
        updateOptions(data);
      }
    };
    const run = () => {
      if (request.kind === "refresh") return getBattleOptions(signal).then(updateOptions);
      if (request.kind === "open") {
        return webOperation(
          "player_administration",
          "web.admin.open_battle_setup",
          { "input.page": 1 },
          load,
        );
      }
      const { collection, entry } = request.selection;
      return webOperation(
        "player_administration",
        "web.admin.load_battle_setup",
        {
          "input.collection": collection,
          "input.setup.id": entry.id,
          "input.players.count": entry.player_count,
          "input.bots.count": entry.bot_count,
        },
        load,
      );
    };
    run()
      .catch((failure) => {
        if (!signal.aborted) setError(errorMessage(failure, "Could not load battle options."));
      })
      .finally(() => {
        if (!signal.aborted) setLoading(false);
      });
    return () => controller.abort();
  }, [request, loadSaved, loadHistory]);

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
    setRequest({ kind: options ? "refresh" : "open" });
  }

  function updatePlayer(id: number, edit: Partial<PlayerDraft>) {
    markEdited();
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
    return { ...definition, value, invalid, serverError: parameterErrors[definition.key] };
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
  const selectedBots = bots.map((bot) => ({
    ...bot,
    connector: findBotConnector(bot, connectors),
  }));
  const blockers = options ? rosterBlockers(options, players, bots) : [];
  if (!options?.maps.some((choice) => choice.id === map)) blockers.unshift("Select a map.");
  if (!validDuration) blockers.push("Enter a valid battle duration.");
  const invalidParameters =
    parameterFields.some((field) => field.invalid) || Object.keys(parameterErrors).length > 0;
  if (invalidParameters) blockers.push("Review the highlighted battle parameters.");
  selectedBots.forEach((bot, index) => {
    if (!options?.custom_vehicles.some((choice) => choice.id === bot.loadout.vehicle))
      blockers.push(`Select a vehicle for Bot ${index + 1}.`);
    if (bot.behavior === "connector" && !bot.connector)
      blockers.push(`Select an available behavior for Bot ${index + 1}.`);
  });
  const canLaunch = options && !saving && !loading && blockers.length === 0;
  const mapName = options?.maps.find((choice) => choice.id === map)?.name ?? "Unavailable map";
  const workflowAttributes = {
    "input.players.count": players.length,
    "input.bots.count": bots.length,
    "input.arena_type_id": Number(map),
  };
  async function snapshot(parent: Context) {
    if (!options || map === "") throw new Error("Select a map.");
    const parameters = Object.fromEntries(
      parameterFields.map(({ key, value }) => [key, Number(value)]),
    );
    const signal = new AbortController().signal;
    const roster = await prepareBattleRoster(options, players, bots, {
      custom: (vehicle) => getBattleLoadout(vehicle, signal, parent),
      owned: (account, inventory) => getOwnedBattleLoadout(account, inventory, signal, parent),
    });
    return {
      arena_type: map,
      duration_seconds: durationSeconds,
      parameters,
      ...roster,
    };
  }

  async function saveNamed(name: string) {
    setSaving(true);
    setError("");
    try {
      await webOperation(
        "player_administration",
        "web.admin.capture_battle_setup",
        workflowAttributes,
        async (parent) => {
          const setup = await snapshot(parent);
          await saveBattleSetup(name, mapName, setup, parent);
          await loadSaved(1, parent);
        },
      );
      setSource("initial");
      setNotice(`Saved ${name}.`);
      return true;
    } catch (failure) {
      setError(errorMessage(failure, "The setup could not be saved."));
      return false;
    } finally {
      setSaving(false);
    }
  }

  function clearParameterError(key: string) {
    if (parameterErrors[key]) {
      setParameterErrors({});
      setError("");
    }
  }

  async function launch() {
    if (!canLaunch) return;
    setSaving(true);
    setError("");
    setReceipt(undefined);
    try {
      await webOperation(
        "player_administration",
        "web.admin.launch_battle_setup",
        workflowAttributes,
        async (parent) => {
          const setup = await snapshot(parent);
          const started = await startBattle(
            {
              ...setup,
              bots: setup.bots.map((bot) => ({
                team: bot.team,
                behavior: bot.behavior,
                connector_id: findBotConnector(bot, connectors)?.id,
                loadout: bot.loadout,
              })),
              parameters: Object.fromEntries(
                parameterFields
                  .filter((field) => Number(field.value) !== field.default)
                  .map((field) => [field.key, Number(field.value)]),
              ),
              players: setup.players.map(
                ({ name: _name, unselected: _unselected, ...seat }) => seat,
              ),
            },
            parent,
          );
          setReceipt({ joined: started.players_handed_off, requested: players.length });
          setNotice("");
          setSource(started.history_saved ? "saved" : "initial");
          setWarnings(
            started.history_saved
              ? []
              : ["The battle started, but its settings could not be saved to history."],
          );
          setPlayers(setup.players.map(restorePlayer));
          if (started.history_saved) await loadHistory(1, parent);
          refresh();
        },
      );
    } catch (failure) {
      const issues: Record<string, string> = {};
      for (const key of ["duration_seconds", ...parameterFields.map((field) => field.key)]) {
        const message = fieldError(failure, key);
        if (message) issues[key] = message;
      }
      setParameterErrors(issues);
      if (parameterFields.some((field) => issues[field.key])) setExpanded(true);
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
    configuring?.kind === "owned" && selectedPlayer?.garageSeat.kind === "owned"
      ? { account: selectedPlayer.account_id, inventory: selectedPlayer.garageSeat.inventoryId }
      : undefined;
  const catalogLoadout =
    configuring?.kind === "custom" && selectedPlayer?.catalogSeat.kind === "custom"
      ? selectedPlayer.catalogSeat.loadout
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
  const nextBotTeam = players.length === 0 && !bots.some((bot) => bot.team === 1) ? 1 : 2;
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
                error={!validDuration || Boolean(parameterErrors.duration_seconds)}
                helperText={
                  parameterErrors.duration_seconds ??
                  (validDuration
                    ? undefined
                    : `Enter ${limits.min_duration_seconds / 60} to ${limits.max_duration_seconds / 60} minutes in steps of ${limits.duration_step_seconds / 60}.`)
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
                  clearParameterError("duration_seconds");
                  setDuration(event.target.value);
                }}
              />
            </Stack>
            <Stack spacing={1} alignItems="start">
              {notice && <Alert severity="success">{notice}</Alert>}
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
            <BattleLibrary
              saved={saved}
              history={history}
              canSave={map !== "" && validDuration && !invalidParameters}
              onSave={saveNamed}
              onLoad={(selection) => {
                setError("");
                setLoading(true);
                setRequest({ kind: "load", selection });
              }}
            />
            <BattleParameterEditor
              fields={parameterFields}
              expanded={expanded}
              onToggle={setExpanded}
              onChange={(key, value) => {
                markEdited();
                clearParameterError(key);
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
                <Alert severity="info">Players appear here when connected.</Alert>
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
                getOptionKey={({ id }) => id}
                onChange={(_, player) => {
                  if (player) {
                    markEdited();
                    setPlayerSearch("");
                    setPlayers([
                      ...players,
                      {
                        name: player.name,
                        account_id: player.id,
                        team: 1,
                        picker: "garage",
                        catalogSeat: { kind: "unselected" },
                        ownedEdits: {},
                        garageSeat: garageSeatFromChoice(
                          player.vehicles.find((vehicle) => !vehicle.unavailable_reason)?.id,
                        ),
                      },
                    ]);
                  }
                }}
                renderInput={(params) => <TextField {...params} label="Add connected player" />}
              />
              {players.map((player) => {
                const available = options.players.find(({ id }) => id === player.account_id);
                const name = available?.name ?? player.name;
                const playerUnavailable =
                  available?.unavailable_reason ??
                  (available ? null : "This player is no longer available.");
                const vehicles = available?.vehicles ?? [];
                const selectingCustom = player.picker === "catalog";
                const selectedGarage = garageChoice(player.garageSeat);
                const customVehicle =
                  player.catalogSeat.kind === "custom"
                    ? player.catalogSeat.loadout.vehicle
                    : undefined;
                const editableVehicle = selectingCustom
                  ? options.custom_vehicles.some(({ id }) => id === customVehicle)
                  : vehicles.some(
                      ({ id, unavailable_reason }) => id === selectedGarage && !unavailable_reason,
                    );
                const choices = options.observer_available
                  ? [...vehicles, { id: observerChoice, name: "Observer" }]
                  : vehicles;
                return (
                  <RosterCard
                    key={player.account_id}
                    title={name}
                    remove={() => {
                      markEdited();
                      setPlayers(players.filter((entry) => entry !== player));
                    }}
                  >
                    {playerUnavailable && <Alert severity="warning">{playerUnavailable}</Alert>}
                    <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
                      <ChoiceSelect
                        label={`Team for ${name}`}
                        value={player.team}
                        choices={TEAM_OPTIONS}
                        onChange={(team) => {
                          if (team !== "")
                            updatePlayer(player.account_id, { team, tactical_unit: undefined });
                        }}
                      />
                      <ChoiceSelect
                        label={`Tactical unit for ${name}`}
                        value={player.tactical_unit ?? ""}
                        choices={tacticalUnitChoices(players, player.team)}
                        placeholder="No tactical unit"
                        onChange={(unit) =>
                          updatePlayer(player.account_id, {
                            tactical_unit: unit === "" ? undefined : unit,
                          })
                        }
                      />
                      {selectingCustom ? (
                        <BattleVehiclePicker
                          label={`Custom vehicle for ${name}`}
                          vehicle={customVehicle}
                          vehicles={options.custom_vehicles}
                          disabled={Boolean(playerUnavailable)}
                          onChange={(vehicle) =>
                            updatePlayer(player.account_id, {
                              catalogSeat:
                                vehicle === undefined
                                  ? { kind: "unselected" }
                                  : { kind: "custom", loadout: emptyLoadout(vehicle) },
                            })
                          }
                        />
                      ) : (
                        <BattleVehiclePicker
                          label={`Vehicle for ${name}`}
                          vehicle={selectedGarage}
                          vehicles={choices}
                          disabled={Boolean(playerUnavailable)}
                          onChange={(vehicle) =>
                            updatePlayer(player.account_id, {
                              garageSeat: garageSeatFromChoice(vehicle),
                            })
                          }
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
                            picker: selectingCustom ? "garage" : "catalog",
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
                        team: nextBotTeam,
                        behavior: "stationary",
                        loadout: emptyLoadout(),
                      },
                    ]);
                  }}
                >
                  Add bot
                </Button>
              </Stack>
              {selectedBots.map((bot, index) => {
                const { key, team, behavior, connector_name, connector, loadout } = bot;
                const value = behavior === "stationary" ? "stationary" : (connector?.id ?? "");
                const unavailable = behavior === "connector" && connector === undefined;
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
                          const selected = connectors.find(({ id }) => id === target.value);
                          updateBot(key, {
                            behavior: selected ? "connector" : "stationary",
                            connector_name: selected?.name,
                          });
                        }}
                        slotProps={{ select: { native: true }, inputLabel: { shrink: true } }}
                      >
                        <option value="stationary">Stationary</option>
                        {unavailable && (
                          <option value={value} disabled>
                            {connector_name
                              ? `${connector_name} (unavailable)`
                              : "Connector unavailable"}
                          </option>
                        )}
                        {connectors.map(({ id, name }) => (
                          <option key={id} value={id}>
                            {name}
                          </option>
                        ))}
                      </TextField>
                      <BattleVehiclePicker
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
                Each team needs a combat vehicle. You can start with bots only. Up to{" "}
                {limits.max_entrants} entrants.
              </Typography>
              {blockers.length > 0 && (
                <Alert severity="info" id="battle-launch-blockers">
                  <Typography variant="subtitle2">Before starting the battle</Typography>
                  <Box component="ul" sx={{ m: 0, pl: 2 }}>
                    {blockers.map((reason) => (
                      <li key={reason}>{reason}</li>
                    ))}
                  </Box>
                </Alert>
              )}
              <Button
                variant="contained"
                aria-describedby={blockers.length ? "battle-launch-blockers" : undefined}
                disabled={!canLaunch}
                onClick={() => void launch()}
              >
                Start battle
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
              updatePlayer(configuring.id, { catalogSeat: { kind: "custom", loadout } });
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

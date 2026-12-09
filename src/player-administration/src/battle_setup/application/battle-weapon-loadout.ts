import type { CustomBattleLoadout, CustomBattleLoadoutOptions } from "./battle-contracts";

export function resolveBattleWeapon(
  catalog: CustomBattleLoadoutOptions | undefined,
  edits: CustomBattleLoadout | undefined,
) {
  const baseModules = { ...catalog?.stock_modules, ...catalog?.current?.modules };
  const modules = { ...baseModules, ...edits?.modules };
  const weapon = catalog?.weapons.find(
    ({ turret, gun }) => turret === modules.Turret && gun === modules.Gun,
  );
  const shells = weapon?.ammunition ?? catalog?.ammunition ?? [];
  const capacity = weapon?.ammunition_capacity ?? catalog?.ammunition_capacity ?? 0;
  let ammunition = edits?.ammunition ?? catalog?.current?.ammunition;
  if (ammunition) {
    const allowed = new Set(shells.map(({ id }) => id));
    const compatible =
      ammunition.every(([id]) => allowed.delete(id)) &&
      ammunition.reduce((sum, [, count]) => sum + count, 0) <= capacity;
    if (!compatible) ammunition = shells.map(({ id, default_count }) => [id, default_count]);
  }
  return { baseModules, modules, weapon, shells, capacity, ammunition };
}

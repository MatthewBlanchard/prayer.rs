/**
 * Goal registry mapping every declarative GoalType to its Goal implementation.
 */

import {
  deprecatedGoalMessage,
  type GoalOptionsMap,
  type GoalType,
  GoalValidationError,
  isGoalType,
  validateGoalOptions,
} from "../protocol/goals.js";
import {
  buyAtStation,
  enhancedMiningRun,
  ensureCargo,
  ensureHull,
  ensureLoadout,
  ensureMarketbook,
  fuelRescue,
  loadAtStation,
  mineUntilFull,
  mineWithJettison,
  miningRun,
  prepareAtStation,
  processTowedWreck,
  sellAtStation,
  sellAtStationPriced,
  transferStorageToFaction,
  unloadAtStation,
} from "./compounds/index.js";
import type { Goal, GoalContext } from "./goal-context.js";
import {
  abandonMission,
  acceptMission,
  acceptShipment,
  buyItems,
  cancelOrders,
  commissionShip,
  completeMission,
  craft,
  createBuyOrder,
  createSellOrder,
  deliverShipment,
  depositCreditsToFaction,
  depositToFactionStorage,
  depositToStorage,
  disposeTowedWreck,
  dockAt,
  ensureCreditsFromFaction,
  ensureDocked,
  ensureEmptyCargo,
  ensureFueled,
  ensureRepaired,
  ensureUndocked,
  executeActions,
  facilityBuild,
  facilityJobAdd,
  facilityUpgrade,
  giftToPlayer,
  goToPoi,
  installMod,
  jettisonCargo,
  listCargoForSale,
  loadFromFactionStorage,
  loadFromStorage,
  loadPassenger,
  lootWreck,
  navigateToIdentifier,
  navigateToSystem,
  navigateViaRoute,
  pumpFuelToShip,
  salvageWreck,
  scan,
  sellItems,
  sellOrDepositCargo,
  setHome,
  survey,
  towWreck,
  transferShip,
  transferStorage,
  uninstallMod,
  unloadPassenger,
  useItem,
  withdrawCreditsFromFaction,
  withdrawFromFactionStorage,
} from "./primitives/index.js";
import { runSequence } from "./sequence.js";

function createSequenceGoal(opts: GoalOptionsMap["sequence"]): Goal {
  const childGoals = opts.steps.map((step) =>
    createGoal(step.type, (step.options ?? {}) as GoalOptionsMap[typeof step.type]),
  );
  const label = opts.name ?? `sequence(${opts.steps.map((s) => s.type).join(" -> ")})`;
  return {
    name: label,
    async isSatisfied(ctx: GoalContext): Promise<boolean> {
      for (const child of childGoals) {
        if (!(await child.isSatisfied(ctx))) return false;
      }
      return true;
    },
    async execute(ctx: GoalContext) {
      return runSequence(label, childGoals, ctx);
    },
  };
}

export function createGoal<T extends GoalType>(type: T, options: GoalOptionsMap[T]): Goal {
  switch (type) {
    // Navigation & docking primitives
    case "navigate-to-system":
      return navigateToSystem(options as GoalOptionsMap["navigate-to-system"]);
    case "navigate-to-identifier":
      return navigateToIdentifier(options as GoalOptionsMap["navigate-to-identifier"]);
    case "navigate-via-route":
      return navigateViaRoute(options as GoalOptionsMap["navigate-via-route"]);
    case "go-to-poi":
      return goToPoi(options as GoalOptionsMap["go-to-poi"]);
    case "dock-at":
      return dockAt(options as GoalOptionsMap["dock-at"]);
    case "ensure-docked":
      return ensureDocked();
    case "ensure-undocked":
      return ensureUndocked();

    // Ship service & fitting primitives
    case "ensure-fueled":
      return ensureFueled(options as GoalOptionsMap["ensure-fueled"]);
    case "pump-fuel-to-ship":
      return pumpFuelToShip(options as GoalOptionsMap["pump-fuel-to-ship"]);
    case "ensure-repaired":
      return ensureRepaired();
    case "set-home":
      return setHome();
    case "install-mod":
      return installMod(options as GoalOptionsMap["install-mod"]);
    case "uninstall-mod":
      return uninstallMod(options as GoalOptionsMap["uninstall-mod"]);
    case "use-item":
      return useItem(options as GoalOptionsMap["use-item"]);

    // Cargo & storage primitives
    case "sell-or-deposit-cargo":
      return sellOrDepositCargo(options as GoalOptionsMap["sell-or-deposit-cargo"]);
    case "ensure-empty-cargo":
      return ensureEmptyCargo(options as GoalOptionsMap["ensure-empty-cargo"]);
    case "jettison-cargo":
      return jettisonCargo(options as GoalOptionsMap["jettison-cargo"]);
    case "load-from-storage":
      return loadFromStorage(options as GoalOptionsMap["load-from-storage"]);
    case "deposit-to-storage":
      return depositToStorage(options as GoalOptionsMap["deposit-to-storage"]);
    case "deposit-to-faction-storage":
      return depositToFactionStorage(options as GoalOptionsMap["deposit-to-faction-storage"]);
    case "withdraw-from-faction-storage":
      return withdrawFromFactionStorage(options as GoalOptionsMap["withdraw-from-faction-storage"]);
    case "load-from-faction-storage":
      return loadFromFactionStorage(options as GoalOptionsMap["load-from-faction-storage"]);
    case "transfer-storage":
      return transferStorage(options as GoalOptionsMap["transfer-storage"]);
    case "transfer-ship":
      return transferShip(options as GoalOptionsMap["transfer-ship"]);
    case "ensure-credits-from-faction":
      return ensureCreditsFromFaction(options as GoalOptionsMap["ensure-credits-from-faction"]);
    case "withdraw-credits-from-faction":
      return withdrawCreditsFromFaction(options as GoalOptionsMap["withdraw-credits-from-faction"]);
    case "deposit-credits-to-faction":
      return depositCreditsToFaction(options as GoalOptionsMap["deposit-credits-to-faction"]);
    case "gift-to-player":
      return giftToPlayer(options as GoalOptionsMap["gift-to-player"]);

    // Market primitives
    case "buy-items":
      return buyItems(options as GoalOptionsMap["buy-items"]);
    case "sell-items":
      return sellItems(options as GoalOptionsMap["sell-items"]);
    case "list-cargo-for-sale":
      return listCargoForSale(options as GoalOptionsMap["list-cargo-for-sale"]);
    case "create-buy-order":
      return createBuyOrder(options as GoalOptionsMap["create-buy-order"]);
    case "create-sell-order":
      return createSellOrder(options as GoalOptionsMap["create-sell-order"]);
    case "cancel-orders":
      return cancelOrders(options as GoalOptionsMap["cancel-orders"]);

    // Operations, missions, salvage, passengers, facilities, crafting, escape hatch
    case "scan":
      return scan(options as GoalOptionsMap["scan"]);
    case "survey":
      return survey();
    case "accept-mission":
      return acceptMission(options as GoalOptionsMap["accept-mission"]);
    case "complete-mission":
      return completeMission(options as GoalOptionsMap["complete-mission"]);
    case "abandon-mission":
      return abandonMission(options as GoalOptionsMap["abandon-mission"]);
    case "salvage-wreck":
      return salvageWreck(options as GoalOptionsMap["salvage-wreck"]);
    case "loot-wreck":
      return lootWreck(options as GoalOptionsMap["loot-wreck"]);
    case "tow-wreck":
      return towWreck(options as GoalOptionsMap["tow-wreck"]);
    case "dispose-towed-wreck":
      return disposeTowedWreck(options as GoalOptionsMap["dispose-towed-wreck"]);
    case "load-passenger":
      return loadPassenger(options as GoalOptionsMap["load-passenger"]);
    case "unload-passenger":
      return unloadPassenger(options as GoalOptionsMap["unload-passenger"]);
    case "accept-shipment":
      return acceptShipment(options as GoalOptionsMap["accept-shipment"]);
    case "deliver-shipment":
      return deliverShipment(options as GoalOptionsMap["deliver-shipment"]);
    case "facility-build":
      return facilityBuild(options as GoalOptionsMap["facility-build"]);
    case "facility-upgrade":
      return facilityUpgrade(options as GoalOptionsMap["facility-upgrade"]);
    case "facility-job-add":
      return facilityJobAdd(options as GoalOptionsMap["facility-job-add"]);
    case "commission-ship":
      return commissionShip(options as GoalOptionsMap["commission-ship"]);
    case "craft":
      return craft(options as GoalOptionsMap["craft"]);
    case "execute-actions":
      return executeActions(options as GoalOptionsMap["execute-actions"]);

    // Compounds
    case "mine-until-full":
      return mineUntilFull(options as GoalOptionsMap["mine-until-full"]);
    case "mine-with-jettison":
      return mineWithJettison(options as GoalOptionsMap["mine-with-jettison"]);
    case "prepare-at-station":
      return prepareAtStation(options as GoalOptionsMap["prepare-at-station"]);
    case "sell-at-station":
      return sellAtStation(options as GoalOptionsMap["sell-at-station"]);
    case "mining-run":
      return miningRun(options as GoalOptionsMap["mining-run"]);
    case "enhanced-mining-run":
      return enhancedMiningRun(options as GoalOptionsMap["enhanced-mining-run"]);
    case "buy-at-station":
      return buyAtStation(options as GoalOptionsMap["buy-at-station"]);
    case "sell-at-station-priced":
      return sellAtStationPriced(options as GoalOptionsMap["sell-at-station-priced"]);
    case "load-at-station":
      return loadAtStation(options as GoalOptionsMap["load-at-station"]);
    case "unload-at-station":
      return unloadAtStation(options as GoalOptionsMap["unload-at-station"]);
    case "transfer-storage-to-faction":
      return transferStorageToFaction(options as GoalOptionsMap["transfer-storage-to-faction"]);
    case "fuel-rescue":
      return fuelRescue(options as GoalOptionsMap["fuel-rescue"]);
    case "process-towed-wreck":
      return processTowedWreck(options as GoalOptionsMap["process-towed-wreck"]);

    // Reconciling ensure-* compounds
    case "ensure-cargo":
      return ensureCargo(options as GoalOptionsMap["ensure-cargo"]);
    case "ensure-hull":
      return ensureHull(options as GoalOptionsMap["ensure-hull"]);
    case "ensure-loadout":
      return ensureLoadout(options as GoalOptionsMap["ensure-loadout"]);
    case "ensure-marketbook":
      return ensureMarketbook(options as GoalOptionsMap["ensure-marketbook"]);

    // Atomic multi-step pipeline
    case "sequence":
      return createSequenceGoal(options as GoalOptionsMap["sequence"]);
  }
}

export function createGoalFromRaw(type: string, rawOptions: unknown): {
  type: GoalType;
  options: GoalOptionsMap[GoalType];
  goal: Goal;
} {
  const deprecated = deprecatedGoalMessage(type);
  if (deprecated) {
    throw new GoalValidationError(deprecated);
  }
  if (!isGoalType(type)) {
    throw new GoalValidationError(`Unknown goal type: '${type}'`);
  }
  const options = validateGoalOptions(type, rawOptions);
  const goal = createGoal(type, options);
  return { type, options, goal };
}

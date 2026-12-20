import type { Context } from "@opentelemetry/api";
import { useCallback, useEffect, useRef, useState } from "react";
import { errorMessage } from "../../../../../shared-infrastructure/src/infrastructure/web/http";
import type { BattleCollection, BattlePage } from "../../application/battle-contracts";
import { listBattleSetups } from "../../infrastructure/battle-api";

export function useBattleCollection(collection: BattleCollection) {
  const [page, setPage] = useState(1);
  const [result, setResult] = useState<BattlePage>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<{ page: number; message: string }>();
  const request = useRef<AbortController | undefined>(undefined);

  const load = useCallback(
    async (requestedPage: number, workflow?: Context) => {
      request.current?.abort();
      const controller = new AbortController();
      request.current = controller;
      setLoading(true);
      setError(undefined);
      try {
        const current = await listBattleSetups(
          collection,
          requestedPage,
          controller.signal,
          workflow,
        );
        if (controller.signal.aborted) return;
        setPage(requestedPage);
        setResult(current);
        return current;
      } catch (failure) {
        if (!controller.signal.aborted)
          setError({ page: requestedPage, message: errorMessage(failure) });
      } finally {
        if (!controller.signal.aborted) setLoading(false);
      }
    },
    [collection],
  );

  useEffect(() => () => request.current?.abort(), []);
  useEffect(() => {
    if (!result || loading) return;
    const refresh = () => void load(page);
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [load, loading, page, result]);

  return { collection, page, result, loading, error, load };
}

export type BattleCollectionView = ReturnType<typeof useBattleCollection>;

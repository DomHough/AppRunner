import { useCallback, useRef, useState } from "react";
import { api, type DockerStatus } from "./api";

import { usePoll } from "./usePoll";

const POLL_MS = 20000;
const STARTING_POLL_MS = 2000;
const START_TIMEOUT_MS = 3 * 60 * 1000;

/** Polls whether the Docker daemon answers; `start` launches Docker Desktop and waits for it. */
export function useDocker(onError: (msg: string) => void) {
  const [status, setStatus] = useState<DockerStatus | null>(null);
  const [starting, setStarting] = useState(false);
  const startedAt = useRef(0);

  const apply = useCallback(
    (status: DockerStatus | null) => {
      setStatus(status);
      if (status === "running") {
        setStarting(false);
        startedAt.current = 0;
      } else if (startedAt.current && Date.now() - startedAt.current > START_TIMEOUT_MS) {
        setStarting(false);
        startedAt.current = 0;
        onError("Docker did not become ready in 3 minutes. Check Docker Desktop.");
      }
    },
    [onError],
  );
  const check = usePoll(api.dockerStatus, apply, starting ? STARTING_POLL_MS : POLL_MS);

  const start = useCallback(async () => {
    try {
      await api.startDocker();
      startedAt.current = Date.now();
      setStarting(true);
    } catch (e) {
      onError(String(e));
    }
  }, [onError]);

  return { status, starting, start, recheck: check };
}

import { useEffect, useState } from "react";
import { api } from "../api";
import { nextFreePort } from "../ports";

interface Props {
  /** The port that is taken. */
  from: number;
  /** Ports to stay away from, so the fix does not create the next conflict. */
  claimed: ReadonlySet<number>;
  label: (port: number) => string;
  onMove: (port: number) => void;
}

/** One-click fix for a port conflict. Appears once a free port is known, and checks it again when used. */
export default function MovePort({ from, claimed, label, onMove }: Props) {
  const [port, setPort] = useState<number | null>(null);
  const [attempt, setAttempt] = useState(0);
  const taken = [...claimed].sort((a, b) => a - b).join();

  useEffect(() => {
    let live = true;
    nextFreePort(from + 1, new Set(taken.split(",").map(Number)))
      .then((p) => live && setPort(p))
      .catch(() => live && setPort(null));
    return () => {
      live = false;
    };
  }, [from, taken, attempt]);

  if (port === null) return null;
  return (
    <button
      className="ar-btn small primary"
      onClick={async () => {
        const free = await api.portIsFree(port).catch(() => false);
        if (free) onMove(port);
        else setAttempt((n) => n + 1); // taken in the meantime: offer the next one instead
      }}
    >
      {label(port)}
    </button>
  );
}

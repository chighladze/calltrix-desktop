import { useEffect, useRef } from "react";
import {
  subscribeToIncomingCallActionUpdates,
  type IncomingCallActionUpdate,
} from "../utils/incomingCallActionChannel";

export function useIncomingCallActionUpdates(
  onUpdate: (update: IncomingCallActionUpdate) => void,
): void {
  const onUpdateRef = useRef(onUpdate);
  onUpdateRef.current = onUpdate;

  useEffect(
    () => subscribeToIncomingCallActionUpdates((update) => onUpdateRef.current(update)),
    [],
  );
}

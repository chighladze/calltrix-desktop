import { Mic, Volume2 } from "lucide-react";
import { useEffect, useRef } from "react";
import { useAudioActivityLevel } from "../hooks/useAudioActivityLevel";

interface Props {
  type: "mic" | "speaker";
}

export function AudioLevelMeter({ type }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const levelRef = useRef(0);
  const rafRef = useRef<number>(0);
  const level = useAudioActivityLevel(type);
  levelRef.current = level;

  useEffect(() => {
    let cancelled = false;
    let smoothed = 0;
    function draw() {
      if (cancelled) return;
      rafRef.current = requestAnimationFrame(draw);

      const canvas = canvasRef.current;
      if (!canvas) return;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;

      const target = Math.min(levelRef.current, 1);
      smoothed += (target - smoothed) * 0.3;

      const w = canvas.width;
      const h = canvas.height;
      const barCount = 20;
      const gap = 2;
      const barW = (w - (barCount - 1) * gap) / barCount;

      ctx.clearRect(0, 0, w, h);

      for (let i = 0; i < barCount; i++) {
        const threshold = (i + 1) / barCount;
        const lit = smoothed >= threshold;
        const x = i * (barW + gap);

        if (lit) {
          if (i < 12) ctx.fillStyle = "#22c55e";
          else if (i < 16) ctx.fillStyle = "#eab308";
          else ctx.fillStyle = "#ef4444";
          ctx.globalAlpha = 0.9;
        } else {
          ctx.fillStyle = "#ffffff";
          ctx.globalAlpha = 0.06;
        }

        ctx.beginPath();
        ctx.roundRect(x, 0, barW, h, 2);
        ctx.fill();
      }
      ctx.globalAlpha = 1;
    }

    draw();

    return () => {
      cancelled = true;
      cancelAnimationFrame(rafRef.current);
    };
  }, [type]);

  const Icon = type === "mic" ? Mic : Volume2;
  const label = type === "mic" ? "Mic Activity" : "Speaker Activity";

  return (
    <div className="space-y-1.5 pt-1">
      <div className="flex items-center gap-1.5">
        <Icon size={11} className="text-surface-400 shrink-0" />
        <span className="text-[10px] text-surface-400 font-medium">{label}</span>
      </div>
      <canvas
        ref={canvasRef}
        width={260}
        height={14}
        className="w-full h-3.5 rounded"
      />
    </div>
  );
}

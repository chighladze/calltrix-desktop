import {
    ArrowLeft,
    ExternalLink,
    Github,
    LifeBuoy,
    ShieldCheck,
} from "lucide-react";
import { useNavigate } from "react-router-dom";

function formatBuildDate(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) {
    return value;
  }

  const day = String(date.getDate()).padStart(2, "0");
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const year = date.getFullYear();

  return `${day}-${month}-${year}`;
}

export function AboutPage() {
  const navigate = useNavigate();
  const version = __APP_VERSION__;
  const buildDate = formatBuildDate(__BUILD_DATE__);
  const platform = navigator.platform || "Unknown";

  const links = [
    {
      href: "https://github.com/chighladze/calltrix-desktop",
      label: "GitHub Repository",
      description: "Source code, releases, roadmap",
      icon: Github,
    },
    {
      href: "https://github.com/chighladze/calltrix-desktop/issues",
      label: "Report an Issue",
      description: "Bug reports and feature requests",
      icon: LifeBuoy,
    },
  ] as const;

  return (
    <div className="flex flex-col h-full bg-surface-950">
      <div className="flex items-center gap-3 h-12 px-4 border-b border-surface-800">
        <button
          onClick={() => navigate("/settings")}
          className="p-1.5 text-surface-400 hover:text-white rounded"
        >
          <ArrowLeft size={18} />
        </button>
        <h2 className="text-sm font-semibold text-white">About</h2>
      </div>

      <div className="flex-1 overflow-y-auto p-4">
        <div className="responsive-list space-y-4 pb-4">
          <div className="card p-4 sm:p-5">
            <div className="flex items-center gap-3 sm:gap-4">
              <img
                src="/logo.png"
                alt="Calltrix"
                className="w-14 h-14 sm:w-16 sm:h-16 rounded-2xl"
              />
              <div className="min-w-0">
                <h1 className="text-lg sm:text-xl font-bold text-white leading-tight">Calltrix</h1>
                <p className="text-xs sm:text-sm text-surface-400 mt-0.5">
                  Windows-first open-source SIP softphone
                </p>
                <p className="text-[11px] sm:text-xs text-surface-500 mt-1">
                  Version {version}
                </p>
              </div>
            </div>
          </div>

          <div className="card p-4 sm:p-5">
            <h3 className="text-xs font-semibold text-surface-300 mb-3">Build Information</h3>
            <div className="space-y-2 text-xs">
              <InfoRow label="Version" value={version} />
              <InfoRow label="Build Date" value={buildDate} />
              <InfoRow label="Platform" value={platform} />
              <InfoRow label="Framework" value="Tauri v2" />
              <InfoRow label="Frontend" value="React + TypeScript" />
              <InfoRow label="Backend" value="Rust" />
            </div>
          </div>

          <div className="card p-4 sm:p-5">
            <h3 className="text-xs font-semibold text-surface-300 mb-3">Resources & Support</h3>
            <div className="space-y-2.5">
              {links.map(({ href, label, description, icon: Icon }) => (
                <a
                  key={href}
                  href={href}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="flex items-center gap-3 rounded-xl border border-white/10 bg-white/5 hover:bg-white/10 px-3 py-2.5 transition-colors"
                >
                  <div className="w-8 h-8 rounded-lg border border-white/10 bg-white/5 flex items-center justify-center text-primary-300">
                    <Icon size={15} />
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="text-xs sm:text-sm text-white truncate">{label}</div>
                    <div className="text-[10px] sm:text-xs text-surface-500 truncate">{description}</div>
                  </div>
                  <ExternalLink size={12} className="text-surface-500" />
                </a>
              ))}
            </div>
          </div>

          <div className="card p-4 sm:p-5 bg-surface-900/50">
            <div className="flex items-start gap-2.5">
              <ShieldCheck size={16} className="text-surface-400 mt-0.5 shrink-0" />
              <p className="text-[11px] sm:text-xs text-surface-400 leading-relaxed">
                Calltrix is free open-source software licensed under the MIT License. Version{" "}
                {version} is a Windows alpha. New accounts use unencrypted UDP and RTP by default.
                Choose TLS + SRTP when your provider supports it.
                Review the compatibility matrix before deployment.
              </p>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

function InfoRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center justify-between gap-3">
      <span className="text-surface-400">{label}</span>
      <span className="text-white text-right break-all">{value}</span>
    </div>
  );
}

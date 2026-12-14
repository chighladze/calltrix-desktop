import {
    ArrowLeft,
    Bell,
    ChevronRight,
    Cog,
    Globe,
    HardDrive,
    Info,
    Mic,
    MonitorPlay,
    Phone,
    Settings,
    User,
} from "lucide-react";
import { useNavigate } from "react-router-dom";

/* ─── Hub menu item ──────────────────────────────────────── */
function MenuItem({
  icon,
  label,
  description,
  to,
}: {
  icon: React.ReactNode;
  label: string;
  description: string;
  to: string;
}) {
  const navigate = useNavigate();
  return (
    <button
      onClick={() => navigate(to)}
      className="flex items-center gap-4 sm:gap-5 w-full px-4 sm:px-5 py-3 sm:py-4 rounded-2xl
                 bg-white/5 hover:bg-white/10 border border-white/5 hover:border-white/10 backdrop-blur-md
                 transition-all group text-left shadow-sm"
    >
      <div className="shrink-0 w-10 h-10 sm:w-12 sm:h-12 rounded-xl bg-white/5 border border-white/10 flex items-center justify-center
                      group-hover:bg-primary-500/20 group-hover:border-primary-500/30 transition-all shadow-inner group-hover:scale-105">
        {icon}
      </div>
      <div className="flex-1 min-w-0">
        <div className="text-sm sm:text-base font-light tracking-wide text-white drop-shadow-sm">{label}</div>
        <div className="text-[10px] sm:text-xs md:text-sm text-surface-500 leading-tight mt-0.5 truncate">
          {description}
        </div>
      </div>
      <ChevronRight className="shrink-0 text-surface-600 group-hover:text-surface-400 transition-colors w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />
    </button>
  );
}

/* ─── Settings Hub Page ──────────────────────────────────── */
export function SettingsPage() {
  const navigate = useNavigate();

  return (
    <div className="flex flex-col h-full">
      {/* Header */}
      <div className="flex items-center gap-3 h-12 sm:h-14 px-4 sm:px-6 border-b border-white/5 bg-surface-950/20 backdrop-blur-sm shrink-0">
        <button
          onClick={() => navigate(-1)}
          className="p-1 sm:p-1.5 text-surface-400 hover:text-white rounded transition-colors"
        >
          <ArrowLeft className="w-4 h-4 sm:w-5 sm:h-5" />
        </button>
        <Settings className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />
        <h2 className="text-xs sm:text-sm md:text-base font-semibold text-white">Settings</h2>
      </div>

      {/* Menu Grid */}
      <div className="flex-1 overflow-y-auto px-3 sm:px-4 md:px-6 py-3 sm:py-4">
        <div className="responsive-list">
          <div className="grid grid-cols-1 gap-1.5 sm:gap-2 pb-4">
            <MenuItem
              icon={<Cog className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="General"
              description="Behavior and window preferences"
              to="/settings/general"
            />
            <MenuItem
              icon={<Mic className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="Audio"
              description="Devices, codecs, ringtone, volume"
              to="/settings/audio"
            />
            <MenuItem
              icon={<Phone className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="Calls"
              description="DTMF, auto answer, incoming calls"
              to="/settings/calls"
            />
            <MenuItem
              icon={<HardDrive className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="Recording"
              description="Unavailable; saved preferences are preserved"
              to="/settings/recording"
            />
            <MenuItem
              icon={<Globe className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="Network"
              description="Media port range"
              to="/settings/network"
            />
            <MenuItem
              icon={<Bell className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="Notifications"
              description="Sounds and incoming call behavior"
              to="/settings/notifications"
            />
            <MenuItem
              icon={<MonitorPlay className="text-primary-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="Advanced"
              description="Reserved for future runtime features"
              to="/settings/advanced"
            />

            {/* Divider */}
            <div className="border-t border-white/10 my-2 sm:my-3 w-11/12 mx-auto" />

            <MenuItem
              icon={<User className="text-accent-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="SIP Account"
              description="Configure SIP registration credentials"
              to="/settings/account"
            />
            <MenuItem
              icon={<Info className="text-surface-400 w-3.5 h-3.5 sm:w-4 sm:h-4 md:w-5 md:h-5" />}
              label="About"
              description="Version, build info"
              to="/settings/about"
            />
          </div>
        </div>
      </div>
    </div>
  );
}

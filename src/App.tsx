import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
import { useAppTheme } from "./hooks/useAppTheme";
import { AppLayout } from "./layouts/AppLayout";
import { CallHistoryPage } from "./pages/CallHistoryPage";
import { ContactsPage } from "./pages/ContactsPage";
import { DialerPage } from "./pages/DialerPage";
import { IncomingCallWindow } from "./pages/IncomingCallWindow";
import { MessagesPage } from "./pages/MessagesPage";
import { MyDayPage } from "./pages/MyDayPage";
import { NotesWindow } from "./pages/NotesWindow";
import { SettingsPage } from "./pages/SettingsPage";
import { AboutPage } from "./pages/settings/AboutPage";
import { AccountSettingsPage } from "./pages/settings/AccountSettingsPage";
import { AdvancedSettingsPage } from "./pages/settings/AdvancedSettingsPage";
import { AudioSettingsPage } from "./pages/settings/AudioSettingsPage";
import { CallsSettingsPage } from "./pages/settings/CallsSettingsPage";
import { GeneralSettingsPage } from "./pages/settings/GeneralSettingsPage";
import { NetworkSettingsPage } from "./pages/settings/NetworkSettingsPage";
import { NotificationSettingsPage } from "./pages/settings/NotificationSettingsPage";
import { RecordingSettingsPage } from "./pages/settings/RecordingSettingsPage";

function App() {
  useAppTheme();

  const isIncomingPopup = window.location.hash.startsWith("#/incoming-call");
  if (isIncomingPopup) {
    return <IncomingCallWindow />;
  }

  const isNotesWindow = window.location.hash.startsWith("#/notes");
  if (isNotesWindow) {
    return <NotesWindow />;
  }

  return (
    <BrowserRouter>
      <Routes>
        <Route path="/incoming-call" element={<IncomingCallWindow />} />
        <Route element={<AppLayout />}>
          <Route path="/" element={<DialerPage />} />
          <Route path="/contacts" element={<ContactsPage />} />
          <Route path="/history" element={<CallHistoryPage />} />
          <Route path="/messages" element={<MessagesPage />} />
          <Route path="/my-day" element={<MyDayPage />} />
          <Route path="/settings" element={<SettingsPage />} />
          <Route path="/settings/general" element={<GeneralSettingsPage />} />
          <Route path="/settings/audio" element={<AudioSettingsPage />} />
          <Route path="/settings/calls" element={<CallsSettingsPage />} />
          <Route path="/settings/recording" element={<RecordingSettingsPage />} />
          <Route path="/settings/network" element={<NetworkSettingsPage />} />
          <Route path="/settings/notifications" element={<NotificationSettingsPage />} />
          <Route path="/settings/video" element={<Navigate to="/settings" replace />} />
          <Route path="/settings/advanced" element={<AdvancedSettingsPage />} />
          <Route path="/settings/account" element={<AccountSettingsPage />} />
          <Route path="/settings/about" element={<AboutPage />} />
        </Route>
      </Routes>
    </BrowserRouter>
  );
}

export default App;

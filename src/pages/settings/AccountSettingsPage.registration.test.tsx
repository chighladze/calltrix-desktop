import { act, create, type ReactTestRenderer } from "react-test-renderer";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "../../../tests/contract/account.json";
import { SipAccountForm } from "../../components/settings/SipAccountForm";
import { AppLayout } from "../../layouts/AppLayout";
import { useAccountStore } from "../../store/accountStore";
import type { Account } from "../../types";
import { accountApi } from "../../utils/api";
import { CONNECTION_PRESETS } from "../../utils/productCapabilities";
import { AccountSettingsPage } from "./AccountSettingsPage";

vi.mock("../../utils/api", () => ({
  accountApi: { getAll: vi.fn(), register: vi.fn(), unregister: vi.fn(), update: vi.fn(), add: vi.fn() },
  settingsApi: { get: async () => ({}), getAnswerHotkey: async () => "", getStartupRecoveryNotices: async () => [] },
  messageApi: { getThreads: async () => [] },
  notesApi: {
    getSummary: async () => ({ dueCount: 0, openCount: 0, completedCount: 0 }),
    getWindowOpen: async () => false,
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => undefined }));
vi.mock("../../hooks/useSipEvents", () => ({ useSipEvents: () => [] }));

const account: Account = { ...fixture, registrationStatus: "unregistered", transport: "udp", srtp: "disabled" };
const handoverError = "Previous SIP account disconnection was not confirmed. Check its status and try again.";
let renderer: ReactTestRenderer;
async function mount() {
  await act(async () => {
    renderer = create(<MemoryRouter><AccountSettingsPage /></MemoryRouter>);
  });
}
function primary(label: string) {
  return renderer.root.findByProps({ "aria-label": `${label} for ${account.label}` });
}

function chooseConnection(value: string) {
  act(() => renderer.root.findByProps({ id: "account-connection" }).props.onChange({ target: { value } }));
}

function changeField(field: string, value: string) {
  act(() => renderer.root.findByType(SipAccountForm).props.onChange(field, value));
}

beforeEach(() => {
  vi.resetAllMocks();
  useAccountStore.setState(useAccountStore.getInitialState(), true);
  vi.mocked(accountApi.getAll).mockResolvedValue([account]);
});
afterEach(() => { act(() => renderer?.unmount()); vi.unstubAllGlobals(); });

describe("registration from account settings", () => {
  it.each(CONNECTION_PRESETS)("shows the $id notice only in account settings", async (preset) => {
    vi.stubGlobal("window", new EventTarget());
    const selected = { ...account, transport: preset.transport, srtp: preset.srtp };
    vi.mocked(accountApi.getAll).mockResolvedValue([selected]);
    useAccountStore.setState({ selectedAccountId: selected.id, accounts: [selected] });
    await act(async () => {
      renderer = create(
        <MemoryRouter>
          <Routes><Route element={<AppLayout />}><Route index element={<AccountSettingsPage />} /></Route></Routes>
        </MemoryRouter>
      );
    });
    expect(renderer.root.findByProps({ role: "note" }).children.join("")).toBe(preset.notice);
    expect(renderer.root.findByProps({ "aria-label": "SIP online status" }).props.title).toBe("Go online");
    const page = JSON.stringify(renderer.toJSON());
    expect(page.indexOf(preset.notice)).toBe(page.lastIndexOf(preset.notice));
    expect(page).not.toMatch(/"(?:Unencrypted|Plain audio)"/);
  });

  it("associates each saved account with its own connection policy", async () => {
    vi.mocked(accountApi.getAll).mockResolvedValueOnce([
      account, { ...account, id: "second", label: "Second", transport: "tls", srtp: "required" },
    ]);
    await mount();
    const [notice, secure] = renderer.root.findAllByProps({ role: "note" });
    expect(notice.children.join("")).toContain("Use a trusted test network only. Calls and messages are unencrypted.");
    expect(secure.children.join("")).toContain("trusted server certificate");
    expect(secure.props.id).not.toBe(notice.props.id);
    expect(notice.props.id).toBeTruthy();
    expect(primary("Connect").props["aria-describedby"]).toBe(notice.props.id);
    expect(renderer.root.findByProps({ "aria-label": "Connect for Second" }).props["aria-describedby"]).toBe(secure.props.id);
    expect(primary("Connect").props.disabled).toBe(false);
    expect(accountApi.register).not.toHaveBeenCalled();
  });

  it.each([
    ["udp", "udp", "disabled", 5060],
    ["tcp", "tcp", "disabled", 5060],
    ["udpTcp", "udpTcp", "disabled", 5060],
    ["tls", "tls", "disabled", 5061],
    ["secure", "tls", "required", 5061],
  ] as const)("defaults to UDP and saves %s once without connecting", async (id, transport, srtp, port) => {
    vi.stubGlobal("window", new EventTarget());
    await mount();
    act(() => renderer.root.findByProps({ "aria-label": "Add SIP account" }).props.onClick());
    expect(renderer.root.findByProps({ id: "account-connection" }).props.value).toBe("udp");
    if (id !== "udp") chooseConnection(id);
    if (id === "udpTcp") {
      expect(renderer.root.findByProps({ role: "note" }).children.join("")).toContain("1,300 bytes");
    }
    changeField("label", "Home");
    changeField("server", "sip.example.invalid");
    changeField("username", "2002");
    const submit = renderer.root.findByType(SipAccountForm).props.onSubmit;
    await act(async () => { submit(); submit(); });
    expect(accountApi.add).toHaveBeenCalledTimes(1);
    expect(accountApi.add).toHaveBeenCalledWith(expect.objectContaining({
      transport, srtp, port,
    }));
    expect(accountApi.register).not.toHaveBeenCalled();
  });

  it.each(["tcp", "udpTcp"] as const)("preserves saved %s and its custom port when editing", async transport => {
    vi.stubGlobal("window", new EventTarget());
    vi.mocked(accountApi.getAll).mockResolvedValueOnce([{ ...account, transport, port: 5150 }]);
    await mount();
    act(() => renderer.root.findByProps({ "aria-label": `Edit ${account.label}` }).props.onClick());
    expect(renderer.root.findByProps({ id: "account-connection" }).props.value).toBe(transport);
    chooseConnection("udp");
    expect(renderer.root.findByType(SipAccountForm).props.passwordReentryRequired).toBe(true);
    chooseConnection(transport);
    changeField("label", "Updated");
    await act(async () => renderer.root.findByType(SipAccountForm).props.onSubmit());
    expect(accountApi.update).toHaveBeenCalledWith(account.id, expect.objectContaining({
      transport, srtp: "disabled", port: 5150,
    }));
  });

  it("never applies the UDP default to unsupported saved security settings", async () => {
    vi.stubGlobal("window", new EventTarget());
    vi.mocked(accountApi.getAll).mockResolvedValueOnce([
      { ...account, transport: "tcp", port: 5060, srtp: "optional" },
    ]);
    await mount();
    act(() => renderer.root.findByProps({ "aria-label": `Edit ${account.label}` }).props.onClick());
    expect(renderer.root.findByProps({ id: "account-connection" }).props.value).toBe("");
    act(() => renderer.root.findByType(SipAccountForm).props.onUseSupportedSettings());
    expect(renderer.root.findByProps({ id: "account-connection" }).props.value).toBe("secure");
    expect(renderer.root.findByType(SipAccountForm).props.passwordReentryRequired).toBe(true);
    expect(renderer.root.findByType(SipAccountForm).props.values.port).toBe("5061");
    expect(accountApi.update).not.toHaveBeenCalled();
  });

  it("requires re-entry on SRTP change and leaves a custom TLS port intact", async () => {
    vi.stubGlobal("window", Object.assign(new EventTarget(), { requestAnimationFrame: vi.fn() }));
    vi.mocked(accountApi.getAll).mockResolvedValueOnce([
      { ...account, port: 5500, transport: "tls", srtp: "required" },
    ]);
    await mount();
    act(() => renderer.root.findByProps({ "aria-label": `Edit ${account.label}` }).props.onClick());
    chooseConnection("tls");
    expect(renderer.root.findByProps({ role: "note" }).children.join("")).toContain("Audio is unencrypted");
    expect(renderer.root.findByType(SipAccountForm).props.passwordReentryRequired).toBe(true);
    await act(async () => renderer.root.findByType(SipAccountForm).props.onSubmit());
    expect(accountApi.update).not.toHaveBeenCalled();
    chooseConnection("secure");
    expect(renderer.root.findByType(SipAccountForm).props.passwordReentryRequired).toBe(false);
    chooseConnection("tls");
    changeField("password", "synthetic");
    await act(async () => renderer.root.findByType(SipAccountForm).props.onSubmit());
    expect(accountApi.update).toHaveBeenCalledWith(account.id, expect.objectContaining({
      transport: "tls", srtp: "disabled", port: 5500, password: "synthetic",
    }));
  });

  it("keeps the draft and explains the history guard when switching an existing UDP account", async () => {
    vi.stubGlobal("window", new EventTarget());
    vi.mocked(accountApi.update).mockRejectedValueOnce("This account has messages. Private details.");
    await mount();
    act(() => renderer.root.findByProps({ "aria-label": `Edit ${account.label}` }).props.onClick());
    expect(renderer.root.findByProps({ id: "account-connection" }).props.value).toBe("udp");
    chooseConnection("secure");
    changeField("password", "synthetic");
    await act(async () => renderer.root.findByType(SipAccountForm).props.onSubmit());
    expect(accountApi.update).toHaveBeenCalledWith(account.id, expect.objectContaining({
      transport: "tls", srtp: "required", port: 5061,
    }));
    expect(renderer.root.findByProps({ id: "account-connection" }).props.value).toBe("secure");
    expect(JSON.stringify(renderer.toJSON())).toContain("Add a new account to change the server, port, SIP transport or identity.");
    expect(JSON.stringify(renderer.toJSON())).not.toContain("Private details");
  });

  it("clears a TLS failure only after a successful edit", async () => {
    vi.stubGlobal("window", new EventTarget());
    vi.mocked(accountApi.getAll).mockResolvedValue([
      { ...account, transport: "tls", srtp: "required", port: 5061 },
    ]);
    vi.mocked(accountApi.register).mockRejectedValueOnce("TLS certificate error from private.example.invalid");
    vi.mocked(accountApi.update).mockRejectedValueOnce("temporary failure").mockResolvedValueOnce(undefined);
    await mount();
    await act(async () => primary("Connect").props.onClick());
    const store = useAccountStore.getState();
    const failure = store.getStatus(account.id);
    act(() => store.applyRegistrationSnapshot(account.id, "unregistered", failure));
    expect(JSON.stringify(renderer.toJSON())).toContain("Check the registrar name and certificate trust");
    expect(JSON.stringify(renderer.toJSON())).not.toContain("private.example.invalid");
    act(() => renderer.root.findByProps({ "aria-label": `Edit ${account.label}` }).props.onClick());
    changeField("label", "Updated");
    await act(async () => renderer.root.findByType(SipAccountForm).props.onSubmit());
    expect(store.getStatus(account.id)).toBe(failure);
    await act(async () => renderer.root.findByType(SipAccountForm).props.onSubmit());
    expect(store.getStatus(account.id)).toBe("unregistered");
    expect(primary("Connect").props.disabled).toBe(false);
    expect(accountApi.register).toHaveBeenCalledTimes(1);
  });

  it("describes a saved active-account edit as a disconnection request", async () => {
    vi.stubGlobal("window", new EventTarget());
    vi.mocked(accountApi.update).mockResolvedValueOnce(undefined);
    useAccountStore.getState().updateRegistrationStatus(account.id, "registered");
    await mount();
    act(() => { renderer.root.findByProps({ "aria-label": `Edit ${account.label}` }).props.onClick(); });
    expect(JSON.stringify(renderer.toJSON())).toContain("Saving requests disconnection");
    act(() => { renderer.root.findByType(SipAccountForm).props.onChange("label", "Updated"); });
    await act(async () => { renderer.root.findByType(SipAccountForm).props.onSubmit(); });
    expect(accountApi.update).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(renderer.toJSON())).toContain("Disconnection was requested");
    expect(JSON.stringify(renderer.toJSON())).not.toContain("was disconnected");
  });

  it("keeps a pending account switch through route changes and stale Offline snapshots", async () => {
    let reject!: (message: string) => void;
    vi.mocked(accountApi.register).mockImplementationOnce(() => new Promise<void>((_resolve, no) => { reject = no; }));
    await mount();
    const connect = primary("Connect").props.onClick as () => void;
    act(() => { connect(); });
    const during = useAccountStore.getState().registrationStatuses[account.id];
    expect(during).toBe("registering");

    act(() => renderer.unmount());
    await mount();
    act(() => {
      useAccountStore.getState().applyRegistrationSnapshot(account.id, "unregistered", during);
      connect();
    });
    expect(primary("Connecting...").props.disabled).toBe(true);
    expect(accountApi.register).toHaveBeenCalledTimes(1);
    await act(async () => { reject(handoverError); });

    const failed = useAccountStore.getState().registrationStatuses[account.id];
    act(() => {
      useAccountStore.getState().applyRegistrationSnapshot(account.id, "unregistered", during);
      useAccountStore.getState().applyRegistrationSnapshot(account.id, "unregistered", failed);
    });
    expect(JSON.stringify(renderer.toJSON())).toContain(handoverError);
    expect(primary("Retry connection").props.disabled).toBe(false);
    expect(useAccountStore.getState().pendingRegistrationActions.size).toBe(0);
  });

  it("shows a rejected handover and keeps the destination retryable", async () => {
    vi.mocked(accountApi.register).mockRejectedValueOnce(handoverError).mockRejectedValueOnce("private backend detail");
    await mount();
    const connect = primary("Connect");
    await act(async () => { connect.props.onClick(); connect.props.onClick(); });
    expect(accountApi.register).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(renderer.toJSON())).toContain(handoverError);
    await act(async () => { primary("Retry connection").props.onClick(); });
    expect(JSON.stringify(renderer.toJSON())).toContain("Could not connect this SIP account");
    expect(JSON.stringify(renderer.toJSON())).not.toContain("private backend detail");
  });

  it("disables pending disconnection and retries Offline through the unregister command", async () => {
    let confirm!: () => void;
    vi.mocked(accountApi.unregister).mockImplementationOnce(() => new Promise<void>(resolve => { confirm = resolve; }));
    useAccountStore.getState().updateRegistrationStatus(account.id, "unregisterFailed");
    await mount();
    const retry = primary("Retry disconnect");
    expect(retry.props["aria-describedby"]).toBeUndefined();
    act(() => { retry.props.onClick(); retry.props.onClick(); });
    expect(primary("Disconnecting…").props.disabled).toBe(true);
    expect(JSON.stringify(renderer.toJSON())).toContain("Waiting for the SIP server to confirm");
    expect(accountApi.unregister).toHaveBeenCalledTimes(1);
    expect(accountApi.register).not.toHaveBeenCalled();
    await act(async () => { confirm(); });
    expect(primary("Connect").props.disabled).toBe(false);
    expect(useAccountStore.getState().getStatus(account.id)).toBe("unregistered");
  });

  it("shows late registrar evidence beside Retry disconnect across navigation", async () => {
    vi.mocked(accountApi.unregister).mockRejectedValueOnce("private backend detail").mockResolvedValueOnce(undefined);
    const store = useAccountStore.getState();
    store.updateRegistrationStatus(account.id, "registered");
    await mount();
    await act(async () => { primary("Disconnect").props.onClick(); });
    expect(primary("Retry disconnect").props.disabled).toBe(false);
    expect(JSON.stringify(renderer.toJSON())).toContain("The SIP server has not confirmed that this account is offline");
    expect(JSON.stringify(renderer.toJSON())).not.toContain("private backend detail");
    act(() => { store.applyRegistrationEvent(account.id, "unregisterFailed", "SIP 503"); });
    expect(JSON.stringify(renderer.toJSON())).toContain("SIP 503");
    expect(JSON.stringify(renderer.toJSON())).not.toContain("Could not disconnect this SIP account. Please try again.");
    act(() => renderer.unmount());
    await mount();
    expect(JSON.stringify(renderer.toJSON())).toContain("SIP 503");
    await act(async () => { primary("Retry disconnect").props.onClick(); });
    expect(primary("Connect").props.disabled).toBe(false);
    expect(JSON.stringify(renderer.toJSON())).not.toContain("SIP 503");
  });

  it("clears the header's TCP error when a Settings retry succeeds", async () => {
    vi.stubGlobal("window", new EventTarget());
    const tcp = { ...account, transport: "tcp" as const };
    vi.mocked(accountApi.getAll).mockResolvedValue([tcp]);
    vi.mocked(accountApi.register).mockRejectedValueOnce("TCP connection failed").mockResolvedValueOnce(undefined);
    useAccountStore.setState({ selectedAccountId: tcp.id, accounts: [tcp] });
    const log = vi.spyOn(console, "error").mockImplementation(() => undefined);
    try {
      await act(async () => {
        renderer = create(
          <MemoryRouter>
            <Routes><Route element={<AppLayout />}><Route index element={<AccountSettingsPage />} /></Route></Routes>
          </MemoryRouter>
        );
      });
      const header = () => renderer.root.findByProps({ "aria-label": "SIP online status" });
      await act(async () => { await header().props.onClick(); });
      expect(header().props.title).toContain("TCP connection failed");
      await act(async () => { primary("Retry connection").props.onClick(); });
      act(() => { useAccountStore.getState().applyRegistrationEvent(tcp.id, "registered", ""); });
      expect(header().props.title).toBe("Go offline");
    } finally {
      log.mockRestore();
    }
  });

  it("clears a failed header disconnect after the Settings retry succeeds", async () => {
    vi.stubGlobal("window", new EventTarget());
    vi.mocked(accountApi.unregister).mockRejectedValueOnce("private IPC detail").mockResolvedValueOnce(undefined);
    const store = useAccountStore.getState();
    useAccountStore.setState({ selectedAccountId: account.id, accounts: [account] });
    store.updateRegistrationStatus(account.id, "registered");
    const log = vi.spyOn(console, "error").mockImplementation(() => undefined);
    try {
      await act(async () => {
        renderer = create(
          <MemoryRouter>
            <Routes><Route element={<AppLayout />}><Route index element={<AccountSettingsPage />} /></Route></Routes>
          </MemoryRouter>
        );
      });
      const header = () => renderer.root.findByProps({ "aria-label": "SIP online status" });
      await act(async () => { await header().props.onClick(); });
      expect(header().props["aria-pressed"]).toBe(true);
      expect(header().props.title).toContain("Could not confirm going offline");
      act(() => { store.applyRegistrationEvent(account.id, "unregisterFailed", "Unregister was not confirmed before timeout"); });
      expect(header().props.title).toContain("Timed out");
      await act(async () => { primary("Retry disconnect").props.onClick(); });
      expect(header().props.title).toBe("Go online");
      await act(async () => { primary("Connect").props.onClick(); });
      act(() => { store.applyRegistrationEvent(account.id, "registered", ""); });
      expect(header().props.title).toBe("Go offline");
      expect(accountApi.unregister).toHaveBeenCalledTimes(2);
    } finally {
      log.mockRestore();
    }
  });
});

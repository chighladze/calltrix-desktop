import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppSettings, CallPopupLifecycleStatus } from "../types";
import accountPayload from "../../tests/contract/account_payload.json";
import completedCallReport from "../../tests/contract/completed_call_report.json";
import answerAudio from "../../tests/contract/answer_audio_preferences.json";
import myDayQuery from "../../tests/contract/my_day_query.json";
import myDaySummary from "../../tests/contract/my_day_summary.json";

const invokeMock = vi.fn();
const onCloseRequestedMock = vi.fn();
const getCurrentWebviewWindowMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: getCurrentWebviewWindowMock,
}));

describe("SIP smoke scenario: register -> call -> hangup", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    onCloseRequestedMock.mockReset();
    onCloseRequestedMock.mockResolvedValue(() => undefined);
    getCurrentWebviewWindowMock.mockReset();
    getCurrentWebviewWindowMock.mockReturnValue({
      listen: onCloseRequestedMock,
    });
  });

  it("sends expected invoke commands in order", async () => {
    const { accountApi, callApi } = await import("./api");

    invokeMock
      .mockResolvedValueOnce(undefined) // register
      .mockResolvedValueOnce(1001) // make_call callId
      .mockResolvedValueOnce(undefined); // hangup

    await accountApi.register("acc-1");
    const callId = await callApi.make("1002", "acc-1");
    await callApi.hangup(callId);

    expect(callId).toBe(1001);
    expect(invokeMock).toHaveBeenNthCalledWith(1, "register_account", { id: "acc-1" });
    expect(invokeMock).toHaveBeenNthCalledWith(2, "make_call", {
      number: "1002",
      accountId: "acc-1",
      enableVideo: false,
    });
    expect(invokeMock).toHaveBeenNthCalledWith(3, "hangup_call", { callId: 1001 });
  });

  it("loads and exports one completed call by its history ID", async () => {
    const { callApi } = await import("./api");
    const id = completedCallReport.reportId;
    invokeMock.mockResolvedValueOnce(completedCallReport)
      .mockResolvedValueOnce("reports/synthetic.json")
      .mockResolvedValueOnce(null);
    const report = await callApi.getCompletedCallReport(id);
    expect(report).toEqual(completedCallReport);
    expect(report?.rtpStartup).toMatchObject({ firstRxMs: 84, firstTxMs: 12 });
    await expect(callApi.exportCompletedCallReport(id)).resolves.toBe("reports/synthetic.json");
    await expect(callApi.getCompletedCallReport("legacy")).resolves.toBeNull();
    expect(invokeMock.mock.calls).toEqual([
      ["get_completed_call_report", { id }],
      ["export_completed_call_report", { id }],
      ["get_completed_call_report", { id: "legacy" }],
    ]);
  });

  it("sends only the My Day range and optional account filter", async () => {
    const { myDayApi } = await import("./api");
    invokeMock.mockResolvedValue(myDaySummary);

    await expect(myDayApi.getSummary("last7", myDayQuery.accountId)).resolves.toStrictEqual(myDaySummary);
    await myDayApi.getSummary("today", null);

    expect(invokeMock.mock.calls).toStrictEqual([
      ["get_my_day", { query: myDayQuery }],
      ["get_my_day", { query: { range: "today", accountId: null } }],
    ]);
  });

  it("does not fall back to all accounts when a My Day request fails", async () => {
    const { myDayApi } = await import("./api");
    const failure = new Error("My Day unavailable");
    invokeMock.mockRejectedValueOnce(failure);

    await expect(myDayApi.getSummary("last7", myDayQuery.accountId)).rejects.toBe(failure);
    expect(invokeMock.mock.calls).toStrictEqual([["get_my_day", { query: myDayQuery }]]);
  });

  it("passes pre-answer audio preferences only when supplied", async () => {
    const { callApi } = await import("./api");
    await callApi.answer(12);
    await callApi.answer(12, false, "hotkey");
    await callApi.answer(12, false, "hotkey", answerAudio);
    await callApi.answer(12, false, undefined, answerAudio);
    expect(invokeMock.mock.calls).toStrictEqual([
      ["answer_call", { callId: 12, enableVideo: false }],
      ["answer_call", { callId: 12, enableVideo: false, source: "hotkey" }],
      ["answer_call", { callId: 12, enableVideo: false, source: "hotkey", audio: answerAudio }],
      ["answer_call", { callId: 12, enableVideo: false, audio: answerAudio }],
    ]);
  });

  it("distinguishes user hangup, automatic cleanup and ringing-only decline", async () => {
    const { callApi } = await import("./api");
    await callApi.hangup(12);
    await callApi.hangup(12, "application");
    await callApi.hangup(12, "decline");
    expect(invokeMock.mock.calls).toStrictEqual([
      ["hangup_call", { callId: 12 }],
      ["hangup_call", { callId: 12, source: "application" }],
      ["hangup_call", { callId: 12, source: "decline" }],
    ]);
  });

  it("uses typed native placement and main-window restore commands", async () => {
    const { windowApi } = await import("./api");
    const unminimize = vi.fn(async () => {});
    getCurrentWebviewWindowMock.mockReturnValue({ unminimize });
    await windowApi.unminimize();
    expect(unminimize).toHaveBeenCalledOnce();
    const request = { label: "incoming-call-42", kind: "incomingCall" as const, savedPosition: { x: -100, y: 200 }, randomize: false, focus: true, bringMainToFront: false };
    invokeMock.mockResolvedValueOnce(request.savedPosition).mockResolvedValueOnce(null);
    await expect(windowApi.placeCallPopup(request)).resolves.toEqual(request.savedPosition);
    await expect(windowApi.placeCallPopup(request)).resolves.toBeNull();
    await windowApi.restoreMainWindowPosition(null);
    expect(invokeMock).toHaveBeenNthCalledWith(1, "place_call_popup", { request });
    expect(invokeMock).toHaveBeenNthCalledWith(2, "place_call_popup", { request });
    expect(invokeMock).toHaveBeenNthCalledWith(3, "restore_main_window_position", { position: null });
  });

  it("reports only a closed lifecycle status for native caller-scoped forwarding", async () => {
    const { windowApi } = await import("./api");
    const statuses: CallPopupLifecycleStatus[] = ["ready", "invalid_route", "runtime_error", "unhandled_rejection"];
    invokeMock.mockResolvedValue(undefined);

    for (const status of statuses) await windowApi.reportCallPopupLifecycle(status);

    expect(invokeMock.mock.calls).toEqual(statuses.map(status => [
      "report_call_popup_lifecycle", { status },
    ]));
  });

  it.each(["tcp", "udpTcp"] as const)("passes %s unchanged through account commands", async transport => {
    const { accountApi } = await import("./api");
    const payload = { ...accountPayload, transport, srtp: "disabled" } as const;
    await accountApi.add(payload);
    await accountApi.update("acc", payload);
    expect(invokeMock.mock.calls).toEqual([
      ["add_account", { payload }],
      ["update_account", { id: "acc", payload }],
    ]);
  });

  it("covers all IPC API wrappers", async () => {
    const {
      accountApi,
      callApi,
      contactApi,
      settingsApi,
      windowApi,
      messageApi,
      presenceApi,
      conferenceApi,
      dataApi,
      notesApi,
    } = await import("./api");

    invokeMock.mockResolvedValue(undefined);

    const addAccountPayload = {
      label: "A",
      server: "sip.local",
      port: 5060,
      username: "1001",
      domain: "local",
      authId: "1001",
      password: "",
      displayName: "User",
      dialingPrefix: "9",
      proxy: "",
      transport: "udp",
      srtp: "disabled",
      iceEnabled: false,
      stunServer: "",
      keepAlive: 15,
      registerRefresh: 300,
      publishPresence: false,
      enabled: true,
    } as const;
    const updateAccountPayload = {
      label: "A",
      server: "sip.local",
      port: 5060,
      username: "1001",
      domain: "local",
      authId: "1001",
      password: "",
      displayName: "User",
      dialingPrefix: "",
      proxy: "",
      transport: "udp",
      srtp: "disabled",
      iceEnabled: false,
      stunServer: "",
      keepAlive: 15,
      registerRefresh: 300,
      publishPresence: false,
      enabled: true,
    } as const;

    await accountApi.getAll();
    await accountApi.add(addAccountPayload);
    await accountApi.update("acc", updateAccountPayload);
    await accountApi.delete("acc");
    await accountApi.register("acc");
    await accountApi.unregister("acc");
    await accountApi.getRegistrationStatus("acc");

    await callApi.make("1002", "acc");
    await callApi.answer(1);
    await callApi.hangup(1);
    await callApi.hold(1, true);
    await callApi.mute(1, true);
    await callApi.transfer({ callId: 1, targetNumber: "1003", attended: false });
    await callApi.sendDtmf({ callId: 1, digits: "123" });
    await callApi.getHistory(10);
    await callApi.clearHistory();
    await callApi.deleteRecord("rec");
    await callApi.getActiveCalls();
    await callApi.getIncomingCallStatus(1);
    await callApi.getQualityDiagnostics();
    await callApi.stopRecording(1);
    await callApi.pollEvents();

    await contactApi.getAll();
    await contactApi.add({
      name: "John",
      number: "1001",
      phone: "",
      mobile: "",
      email: "",
      company: "",
      notes: "",
      starred: false,
    });
    await contactApi.update("c1", {
      name: "John",
      number: "1001",
      phone: "",
      mobile: "",
      email: "",
      company: "",
      notes: "",
      starred: false,
    });
    await contactApi.delete("c1");
    await contactApi.search("john");

    await settingsApi.get();
    const fakeSettings = {} as unknown as AppSettings;
    await settingsApi.update(fakeSettings);
    await settingsApi.getAudioDevices();

    await windowApi.toggleAlwaysOnTop();
    await windowApi.minimize();
    await windowApi.maximize();
    await windowApi.close();

    const notePayload = {
      body: "Follow up on the synthetic order.",
      dueAtUtc: "2030-06-15T12:00:00.000Z",
      contactId: "contact-test",
      callRecordId: "record-test",
      accountId: "account-test",
      subjectName: "Synthetic Contact",
      subjectNumber: "1002",
    };
    await notesApi.list("all");
    await notesApi.create(notePayload);
    await notesApi.update("note-test", notePayload);
    await notesApi.setCompleted("note-test", true);
    await notesApi.delete("note-test");
    await notesApi.getSummary();
    await notesApi.getTheme();
    await notesApi.openWindow({
      callRecordId: "record-test",
      accountId: "account-test",
      subjectName: "Synthetic Contact",
      subjectNumber: "1002",
    });
    await notesApi.getWindowOpen();
    await notesApi.toggleWindow();
    await notesApi.takePendingContext();
    await notesApi.setAlwaysOnTop(true);
    await notesApi.minimizeWindow();
    await notesApi.closeWindow();
    const closeHandler = vi.fn();
    await notesApi.onCloseRequested(closeHandler);

    expect(invokeMock).toHaveBeenCalledWith("list_operator_notes", {
      filter: "all",
    });
    expect(invokeMock).toHaveBeenCalledWith("create_operator_note", {
      payload: notePayload,
    });
    expect(invokeMock).toHaveBeenCalledWith("update_operator_note", {
      id: "note-test",
      payload: notePayload,
    });
    expect(invokeMock).toHaveBeenCalledWith("set_operator_note_completed", {
      id: "note-test",
      completed: true,
    });
    expect(invokeMock).toHaveBeenCalledWith("open_notes_window", {
      context: {
        callRecordId: "record-test",
        accountId: "account-test",
        subjectName: "Synthetic Contact",
        subjectNumber: "1002",
      },
    });
    expect(invokeMock).toHaveBeenCalledWith("get_notes_window_open");
    expect(invokeMock).toHaveBeenCalledWith("toggle_notes_window");
    expect(invokeMock).toHaveBeenCalledWith(
      "set_notes_window_always_on_top",
      { enabled: true },
    );
    expect(invokeMock).toHaveBeenCalledWith("get_notes_theme");
    expect(onCloseRequestedMock).toHaveBeenCalledWith(
      "tauri://close-requested",
      closeHandler,
    );

    await messageApi.send({ remoteNumber: "1002", content: "hi", accountId: "acc" });
    await messageApi.getMessages("thread", 20);
    await messageApi.getThreads();
    await messageApi.deleteThread("thread");
    await messageApi.markRead("thread");

    await presenceApi.subscribe("1002", "acc");

    await conferenceApi.create();
    await conferenceApi.addCall("conf", 1);
    await conferenceApi.removeCall("conf", 1);

    await dataApi.exportContacts("c.csv");
    await dataApi.importContacts("c.csv");
    await dataApi.exportCallHistory("h.csv");

    expect(invokeMock).toHaveBeenCalled();
    expect(invokeMock).toHaveBeenCalledWith("add_account", {
      payload: addAccountPayload,
    });
    expect(invokeMock).toHaveBeenCalledWith("update_account", {
      id: "acc",
      payload: updateAccountPayload,
    });
    expect(invokeMock).toHaveBeenCalledWith("get_incoming_call_status", {
      callId: 1,
    });
    expect("startRecording" in callApi).toBe(false);
    expect(invokeMock).not.toHaveBeenCalledWith("start_recording", expect.anything());
  });

  it("rejects instead of crashing when Notes window metadata is unavailable", async () => {
    const { notesApi } = await import("./api");
    const metadataError = new Error("window metadata unavailable");
    getCurrentWebviewWindowMock.mockImplementationOnce(() => {
      throw metadataError;
    });

    await expect(notesApi.onCloseRequested(vi.fn())).rejects.toBe(metadataError);
  });

  it("sends exact Notes command names and arguments", async () => {
    const { notesApi } = await import("./api");
    invokeMock.mockResolvedValue(undefined);

    const createPayload = {
      body: "Follow up on the synthetic order.",
      dueAtUtc: "2030-06-15T12:00:00.000Z",
      contactId: "contact-test",
      callRecordId: "record-test",
      accountId: "account-test",
      subjectName: "Synthetic Contact",
      subjectNumber: "1002",
    };
    const updatePayload = {
      body: "Follow-up is complete.",
      dueAtUtc: null,
      contactId: null,
      callRecordId: null,
      accountId: null,
      subjectName: null,
      subjectNumber: null,
    };
    const context = {
      callRecordId: "record-test",
      accountId: "account-test",
      subjectName: "Synthetic Contact",
      subjectNumber: "1002",
    };

    await notesApi.list();
    await notesApi.list("completed");
    await notesApi.create(createPayload);
    await notesApi.update("note-test", updatePayload);
    await notesApi.setCompleted("note-test", true);
    await notesApi.setCompleted("note-test", false);
    await notesApi.delete("note-test");
    await notesApi.getSummary();
    await notesApi.takePendingContext();
    await notesApi.openWindow(context);
    await notesApi.openWindow();
    await notesApi.getWindowOpen();
    await notesApi.toggleWindow();
    await notesApi.setAlwaysOnTop(true);
    await notesApi.setAlwaysOnTop(false);
    await notesApi.minimizeWindow();
    await notesApi.closeWindow();
    await notesApi.getTheme();

    expect(invokeMock.mock.calls).toEqual([
      ["list_operator_notes", { filter: "all" }],
      ["list_operator_notes", { filter: "completed" }],
      ["create_operator_note", { payload: createPayload }],
      ["update_operator_note", { id: "note-test", payload: updatePayload }],
      [
        "set_operator_note_completed",
        { id: "note-test", completed: true },
      ],
      [
        "set_operator_note_completed",
        { id: "note-test", completed: false },
      ],
      ["delete_operator_note", { id: "note-test" }],
      ["get_operator_note_summary"],
      ["take_pending_operator_note_context"],
      ["open_notes_window", { context }],
      ["open_notes_window", { context: null }],
      ["get_notes_window_open"],
      ["toggle_notes_window"],
      ["set_notes_window_always_on_top", { enabled: true }],
      ["set_notes_window_always_on_top", { enabled: false }],
      ["notes_window_minimize"],
      ["notes_window_close"],
      ["get_notes_theme"],
    ]);
  });

  it("propagates a Notes IPC failure without retrying", async () => {
    const { notesApi } = await import("./api");
    const ipcError = new Error("notes database unavailable");
    invokeMock.mockRejectedValueOnce(ipcError);

    await expect(notesApi.getSummary()).rejects.toBe(ipcError);
    expect(invokeMock.mock.calls).toEqual([["get_operator_note_summary"]]);
  });
});

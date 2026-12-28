import { act, create, type ReactTestInstance, type ReactTestRenderer } from "react-test-renderer";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import account from "../../tests/contract/account.json";
import { useAccountStore } from "../store/accountStore";
import type { Account, Message, MessageThread } from "../types";
import { MessagesPage } from "./MessagesPage";

const { messageApi, listen } = vi.hoisted(() => ({
  messageApi: {
    getThreads: vi.fn(), getMessages: vi.fn(), send: vi.fn(), retry: vi.fn(), markRead: vi.fn(),
  },
  listen: vi.fn(),
}));
vi.mock("../utils/api", () => ({ messageApi }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("react-router-dom", () => ({ useLocation: () => ({ search: "" }) }));

const sender: Account = { ...account, transport: "udp", srtp: "disabled", registrationStatus: "registered" };
const other = { ...sender, id: "other", label: "Personal" };
const thread: MessageThread = {
  id: "one", remoteNumber: "1002", remoteName: "Jane", accountId: sender.id,
  unreadCount: 0, lastTimestamp: "2026-01-01T00:00:00Z", lastMessage: "Preview",
};
const alternate = { ...thread, id: "two", remoteName: "Pat", accountId: other.id };
const failed: Message = {
  id: "m", threadId: thread.id, remoteNumber: thread.remoteNumber, remoteName: thread.remoteName,
  timestamp: thread.lastTimestamp, accountId: sender.id, direction: "outgoing", status: "failed",
  content: "  Original content  ",
};
let page: ReactTestRenderer;
const text = (node: ReactTestInstance): string => node.children
  .map(child => typeof child === "string" ? child : text(child)).join("");
const button = (label: string) => page.root.findAllByType("button").find(node =>
  node.props["aria-label"] === label || node.props.title === label || text(node).startsWith(label))!;
const click = async (label: string) => { await act(async () => { button(label).props.onClick(); }); };
function typeInto(field: "input" | "textarea", value: string) {
  act(() => { page.root.findByType(field).props.onChange({ target: { value, style: {} } }); });
}

beforeEach(async () => {
  vi.resetAllMocks();
  listen.mockResolvedValue(() => {});
  messageApi.getThreads.mockResolvedValue([alternate, thread]);
  messageApi.getMessages.mockResolvedValue([failed]);
  messageApi.markRead.mockResolvedValue(undefined);
  messageApi.send.mockResolvedValue("new");
  messageApi.retry.mockResolvedValue(failed.id);
  useAccountStore.setState({
    accounts: [other, sender], selectedAccountId: sender.id,
    registrationStatuses: { [sender.id]: "registered" },
  });
  await act(async () => { page = create(<MessagesPage />); });
});
afterEach(() => { act(() => page.unmount()); });

describe("message sender and conversation binding", () => {
  it("retries exactly the failed message once using its original account", async () => {
    await click("Jane");
    const retry = button("Retry");
    await act(async () => { retry.props.onClick(); retry.props.onClick(); });
    expect(messageApi.retry).toHaveBeenCalledTimes(1);
    expect(messageApi.retry).toHaveBeenCalledWith(failed.id, failed.remoteNumber, failed.content, sender.id);
    expect(messageApi.send).not.toHaveBeenCalled();
  });

  it.each([{ accountId: "" }, { accountId: other.id }, { remoteNumber: "987" }, { threadId: "old" }])(
    "blocks retry and reply for mismatched stored identity %j", async mismatch => {
      messageApi.getMessages.mockResolvedValueOnce([{ ...failed, ...mismatch }]);
      await click("Jane");
      expect(button("Retry")).toBeUndefined();
      typeInto("textarea", "reply");
      expect(button("Send").props.disabled).toBe(true);
      await click("Send");
      expect(messageApi.send).not.toHaveBeenCalled();
      expect(messageApi.retry).not.toHaveBeenCalled();
    },
  );

  it("rejects an offline sender and never falls back to another enabled account", async () => {
    act(() => useAccountStore.setState({ registrationStatuses: { [sender.id]: "unregistered" } }));
    await click("Jane");
    expect(text(page.root)).toContain("go online");
    expect(button("Retry")).toBeUndefined();
    typeInto("textarea", "draft");
    await click("Send");
    expect(messageApi.send).not.toHaveBeenCalled();
  });

  it("discards stale reads and drafts when switching threads", async () => {
    let resolve!: (rows: Message[]) => void;
    messageApi.getMessages.mockReturnValueOnce(new Promise<Message[]>(done => { resolve = done; }))
      .mockResolvedValueOnce([]);
    await click("Jane");
    typeInto("textarea", "previous draft");
    await click("Back to messages");
    await click("Pat");
    await act(async () => { resolve([failed]); });
    expect(text(page.root)).not.toContain(failed.content);
    expect(page.root.findByType("textarea").props.value).toBe("");
    expect(button("Retry")).toBeUndefined();
  });

  it("pins a new draft to its account and opens only the matching normalized conversation", async () => {
    await click("New message");
    typeInto("input", "10-02");
    typeInto("textarea", "draft");
    act(() => useAccountStore.setState({ selectedAccountId: other.id, registrationStatuses: { [other.id]: "registered" } }));
    await click("Send");
    expect(messageApi.send).not.toHaveBeenCalled();
    act(() => useAccountStore.setState({ selectedAccountId: sender.id, registrationStatuses: { [sender.id]: "registered" } }));
    await click("Send");
    expect(messageApi.send).toHaveBeenCalledWith({ accountId: sender.id, remoteNumber: "10-02", content: "draft" });
    expect(messageApi.getMessages).toHaveBeenCalledWith(thread.id, 100);
    expect(messageApi.getMessages).not.toHaveBeenCalledWith(alternate.id, 100);
  });

  it("keeps the draft after a failed send and hides raw backend errors", async () => {
    messageApi.send.mockRejectedValueOnce(new Error("synthetic internal failure"));
    await click("Jane");
    typeInto("textarea", "draft");
    await click("Send");
    expect(page.root.findByType("textarea").props.value).toBe("draft");
    expect(text(page.root)).toContain("could not be sent");
    expect(text(page.root)).not.toContain("synthetic internal failure");
  });

  it("explains mixed TCP failure and preserves the draft and UDP registration", async () => {
    messageApi.send.mockRejectedValueOnce("Mixed SIP TCP connection failed");
    await click("Jane");
    typeInto("textarea", "draft");
    await click("Send");
    expect(text(page.root)).toContain("This request needs TCP");
    expect(page.root.findByType("textarea").props.value).toBe("draft");
    expect(useAccountStore.getState().registrationStatuses[sender.id]).toBe("registered");
  });

  it.each(["10-02", "1002\n", "1002@example.invalid", "1".repeat(65), "+*123#"])(
    "keeps a noncanonical legacy thread read-only for %j", async remoteNumber => {
      act(() => page.unmount());
      messageApi.getThreads.mockResolvedValueOnce([{ ...thread, remoteNumber }]);
      messageApi.getMessages.mockResolvedValueOnce([{ ...failed, remoteNumber }]);
      await act(async () => { page = create(<MessagesPage />); });
      await click("Jane");
      expect(text(page.root)).toContain(failed.content);
      expect(text(page.root)).toContain("Verify the number");
      expect(button("Retry")).toBeUndefined();
      typeInto("textarea", "reply");
      await click("Send");
      expect(messageApi.send).not.toHaveBeenCalled();
      expect(messageApi.retry).not.toHaveBeenCalled();
    },
  );

  it.each([{ server: "other.invalid" }, { port: 5068 }, { domain: "other.invalid" }, { username: "other" },
    { transport: "tcp" as const }, { transport: "udpTcp" as const }, { transport: "tls" as const }])(
    "does not send an existing draft after an account identity edit %j", async edit => {
      await click("New message");
      typeInto("input", "1002");
      typeInto("textarea", "draft");
      act(() => useAccountStore.setState({ accounts: [{ ...sender, ...edit }] }));
      expect(text(page.root)).toContain("SIP account changed");
      expect(button("Send").props.disabled).toBe(true);
      await click("Send");
      expect(messageApi.send).not.toHaveBeenCalled();
    },
  );
});

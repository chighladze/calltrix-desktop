import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Account, RegistrationStatus } from "../types";
import { SipAccountCard } from "./SipAccountCard";

function account(overrides: Partial<Account> = {}): Account {
  return {
    id: "account-1",
    label: "Test Account",
    server: "pbx.example.invalid",
    port: 5060,
    username: "115",
    domain: "",
    authId: "115",
    displayName: "Test Account",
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
    ...overrides,
  };
}

function renderCard(
  overrides: Partial<Account> = {},
  unsupportedCapabilities: string[] = [],
  status: RegistrationStatus = "registered",
) {
  return renderToStaticMarkup(
    createElement(SipAccountCard, {
      account: account(overrides),
      status,
      unsupportedCapabilities,
      onEdit: vi.fn(),
      onDelete: vi.fn(),
      onPrimaryAction: vi.fn(),
    }),
  );
}

describe("SipAccountCard", () => {
  it("groups identity, endpoint, transport, prefix, status, and actions", () => {
    const markup = renderCard();

    expect(markup).toContain(">Test Account</h3>");
    expect(markup).toContain(">SIP address</p>");
    expect(markup).toContain(">115@pbx.example.invalid:5060</p>");
    expect(markup).toContain(">Transport</dt>");
    expect(markup).toContain(">UDP + RTP</dd>");
    expect(markup).toContain(">Dial prefix</dt>");
    expect(markup).toContain(">9</dd>");
    expect(markup).toContain(">Online</p>");
    expect(markup).toContain("Registered with the SIP server");
    expect(markup).toContain("Disconnect</button>");
    expect(markup).toContain('aria-label="Edit Test Account"');
    expect(markup).toContain('aria-label="Delete Test Account"');
  });

  it("shows an explicit empty prefix and remediation without vendor fields", () => {
    const markup = renderCard(
      { dialingPrefix: "", transport: "udpTcp", srtp: "required" },
      ["SRTP requires TLS"],
    );

    expect(markup).toContain(">Not set</dd>");
    expect(markup).toContain(">UDP + TCP</dd>");
    expect(markup).toContain("Settings need attention");
    expect(markup).toContain("SRTP requires TLS");
    expect(markup).toContain("Review settings</button>");
    expect(markup).not.toContain("Operator");
  });

  it.each(["tcp", "udpTcp"] as const)("keeps %s retry guidance free of server details", transport => {
    const markup = renderCard({ transport }, [], {
      error: { message: "TCP connection closed on private.example.invalid" },
    });
    expect(markup).toContain("Calls and messages are unencrypted.");
    expect(markup).toContain("TCP connection closed. Reconnect to continue.");
    expect(markup).not.toContain("private.example.invalid");
    expect(markup).toContain("Retry connection</button>");
  });

  it("shows safe certificate guidance and retry without echoing server details", () => {
    const markup = renderCard({ transport: "tls", srtp: "required" }, [], {
      error: { message: "TLS certificate verification failed on private.example.invalid" },
    });

    expect(markup).toContain(">Connection error</p>");
    expect(markup).toContain("Check the registrar name and certificate trust");
    expect(markup).not.toContain("private.example.invalid");
    expect(markup).toContain("Retry connection</button>");
  });

  it("routes disabled accounts to settings instead of offering Connect", () => {
    const markup = renderCard({ enabled: false }, [], "unregistered");

    expect(markup).toContain(">Disabled</p>");
    expect(markup).toContain("Enable in settings</button>");
  });
});

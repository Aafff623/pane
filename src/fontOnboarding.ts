export type FontOnboarding = "new" | "skip";

export function fontOnboardingMode(state: {
  uiFontPromptVersion: string; lastSeenVersion: string; welcomeDismissed: boolean;
}): FontOnboarding {
  if (state.uiFontPromptVersion === "pending-new") return "new";
  return !state.uiFontPromptVersion && !state.lastSeenVersion && !state.welcomeDismissed ? "new" : "skip";
}

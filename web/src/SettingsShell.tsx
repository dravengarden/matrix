import { heldSettings } from "./service/serviceFunctions";
import {useSettingsCardAccess} from "./useCardAccess";
import {productSyncPrincipal} from "./productSyncIdentity";
import {CardAccess} from "./settings/ResourceCards";
import { DesktopThemeShortcutHost } from "./settings/v4/DesktopThemeShortcutHost";
import { DesktopSettingsCenter } from "./settings/v4/DesktopSettingsCenter";
import { ThemePicker } from "./settings/v4/ThemePicker";
import { SettingsAccountConfirmHost } from "./settings/v4/Section8Account";
import type { ThemeAppearance } from "./ui/themes/types";
import { MatrixIntegrationSettings } from "./integration/CowboyIntegrationSettings";
import { MobileSettingsNavigation } from "./MobileSettingsNavigation";
import { useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type ComponentProps } from "react";
import { createPortal } from "react-dom";
import { SurfaceContext } from "./surface/SurfaceProfile";
import { Box, GlobalStyles, useMediaQuery } from "@mui/material";
import FocusTrap from "@mui/material/Unstable_TrapFocus";
import { layerAbove } from "./desktop/commands/desktopKeyOwnership";
import { isTopmostDialog } from "./desktop/commands/modalGuard";
import { ModalLayer } from "./ui/workbench";
import { Notice, useUiTokens } from "./ui/primitives";
import { UI_RADIUS } from "./ui/tokens/designTokens";
import type { SxProps, Theme } from "@mui/material";
import { type SettingsProductFocus } from "./appSettings";
import { NotificationSettingsContent } from "./NotificationSettings";
import { KEYBOARD_INSET_CHANGED_EVENT } from "./keyboardInset";
import { type MachineSummary } from "./protocol";
import { useComposerDebugSetting } from "./composerDebugSetting";
import { useReadingSettings } from "./readingSettings";
import { getFontPreset } from "./fonts";
import { Sheet } from "./Sheet";
import { InfoContent } from "./settings/ServiceAbout";
import { ExperimentsPanel } from "./ExperimentsPanel";
import { type Mode as ThemeMode } from "./theme";
import { isInputVimNormal } from "./desktop/vim/inputVim";
import { type ControlCenterTab } from "./desktop/controlCenterTabs";
import { closestScrollableSettingsSurface, destinationScrollTop, nextSavedSettingsScroll, settingsFocusRevealDelta } from "./settingsDrillInScroll";
import { CONTROL_CENTER_PANEL_EXIT_MS, controlCenterViewTransitionStyles } from "./desktop/controlCenterMotion";

export type MachineChoice = MachineSummary;

export type SettingsTab = ControlCenterTab;

export type ControlCenterViewTransition = {
    finished: Promise<void>;
    ready: Promise<void>;
    skipTransition: () => void;
    updateCallbackDone: Promise<void>;
};

export type ControlCenterViewTransitionDocument = Document & {
    startViewTransition?: (
        update: () => void,
    ) => ControlCenterViewTransition;
};

export type ProviderSettingsTarget = {
    providerId: string;
    autoBeginAuthentication: boolean;
};

export type ProviderSettingsIntent = ProviderSettingsTarget & {
    requestId: number;
};

// Settings surface. Desktop uses the v4 ModalLayer; touch retains the shared
// DetentSheet and its preference-list navigation.
// The touch root page has no in-flow title because the sheet handle already marks
// the surface and the floating footer dismisses it.
export {
  DesktopAccountTabContent,
  DesktopSettingsChoice,
  DesktopSettingsContent,
  DesktopSettingsRow,
  DesktopSettingsSectionTabs,
  DesktopVimConfigRows,
  initialMobileSettingsSection,
  MOBILE_SETTINGS_HEAVY_CONTENT_DELAY_MS,
  machineComponentName,
  MachineNpmUpdateButton,
  MobileSettingsRoute,
  type MobileSettingsSection,
} from "./settings/DesktopSettingsPrimitives";
export {
  MachinesContent,
  ProvidersContent,
} from "./settings/SettingsMachinesPanel";

import {
  initialMobileSettingsSection,
  type MobileSettingsSection,
} from "./settings/DesktopSettingsPrimitives";
import {
  MachinesContent,
  ProvidersContent,
} from "./settings/SettingsMachinesPanel";
import { MobileSettingsRoutesView } from "./settings/MobileSettingsRoutesView";

export function isSettingsEditableTarget(target: EventTarget | null): target is HTMLElement {
    return target instanceof HTMLElement && !isInputVimNormal(target) &&
        (target.matches("input, textarea, select, [contenteditable='true']") || target.closest("[contenteditable='true']") !== null);
}

export function isSettingsTextEntryTarget(target: EventTarget | null): target is HTMLElement {
    if (target instanceof HTMLTextAreaElement) return true;
    if (target instanceof HTMLInputElement) {
        return ![
            "button",
            "checkbox",
            "color",
            "file",
            "hidden",
            "radio",
            "range",
            "reset",
            "submit",
        ].includes(target.type);
    }
    return target instanceof HTMLElement && (
        target.matches("[contenteditable='true']") ||
        target.closest("[contenteditable='true']") !== null
    );
}

/** The Desktop workbench owns its frame and shares the v4 modal layer, rather
 * than inheriting the touch Sheet's padding or Dialog sizing. The focus trap
 * yields to nested live panels (menus, Provider forms, confirmations). */
function DesktopSettingsLayer({ onClose, ...props }: Omit<ComponentProps<typeof DesktopSettingsCenter>, "onOpenThemePicker">): React.JSX.Element {
    const tokens = useUiTokens();
    const frame = useRef<HTMLDivElement>(null);
    const [picker, setPicker] = useState<ThemeAppearance | null>(null);
    const [accountConfirm, setAccountConfirm] = useState<React.ReactNode>(null);
    return createPortal(
        <>
            <Box sx={{ position: "fixed", inset: 0, zIndex: (theme) => theme.zIndex.modal }}>
                <ModalLayer onDismiss={onClose}>
                    <FocusTrap open isEnabled={() => isTopmostDialog(frame.current) && !layerAbove(frame.current)}>
                        <Box ref={frame} tabIndex={-1} role="dialog" aria-modal="true" aria-label="Settings"
                            sx={{
                                display: "flex",
                                flexDirection: "column",
                                width: "min(calc(100vw - 48px), 1480px)",
                                height: "calc(100vh - 48px)",
                                maxWidth: "100%",
                                maxHeight: "100%",
                                minHeight: 0,
                                outline: "none",
                                bgcolor: tokens.surface.panel,
                                border: `1px solid ${tokens.border.strong}`,
                                borderRadius: `${UI_RADIUS.panel}px`,
                                boxShadow: tokens.shadow.overlay,
                                overflow: "hidden",
                            }}>
                            <SettingsAccountConfirmHost.Provider value={setAccountConfirm}>
                                <DesktopSettingsCenter {...props} onClose={onClose} onOpenThemePicker={setPicker} />
                            </SettingsAccountConfirmHost.Provider>
                        </Box>
                    </FocusTrap>
                </ModalLayer>
            </Box>
            {/* Sibling layers, not a picker inside the covered Settings key gate. */}
            {picker && <ThemePicker appearance={picker} onClose={() => setPicker(null)} />}
            {accountConfirm}
        </>,
        document.body,
    );
}

export function SettingsShell({
    open,
    onClose,
    initialTab,
    initialSection,
    initialProviderIntent,
    themeMode,
    onSetThemeMode,
}: {
    open: boolean;
    onClose: () => void;
    initialTab: SettingsTab;
    initialSection: SettingsProductFocus;
    initialProviderIntent?: ProviderSettingsIntent | undefined;
    themeMode: ThemeMode;
    onSetThemeMode: (m: ThemeMode) => void;
}): React.JSX.Element {
    // One tab model is shared by the touch segmented control and Desktop's
    // semantic tablist. Each entry remains independently addressable by key.
    const [tab, setTab] = useState<ControlCenterTab>(initialTab);
    const [renderedTab, setRenderedTab] = useState<ControlCenterTab>(initialTab);

    const [tabPanelVisible, setTabPanelVisible] = useState(true);
    const [mobileSettingsSection, setMobileSettingsSection] = useState<MobileSettingsSection | null>(
        initialMobileSettingsSection(initialTab, initialSection),
    );
    const [fontOpen, setFontOpen] = useState(false);
    // Respect SurfaceContext when mounted inside SurfaceProvider / SurfaceScope
    // (DesktopApp / MobileApp / Storybook) so Desktop never falls back to the
    // touch Settings sheet when the host reports a coarse/no pointer; fall back
    // to the pointer/hover media query only when rendered without SurfaceContext.
    const surface = useContext(SurfaceContext);
    const pointerDesktop = useMediaQuery("(pointer: fine) and (hover: hover)");
    const desktop = surface ? surface.kind === "desktop" : pointerDesktop;
    const access=useSettingsCardAccess(open&&!desktop,productSyncPrincipal()??"");
    const settingsPanelRef = useRef<HTMLDivElement>(null);
    const settingsListRef = useRef<HTMLDivElement>(null);
    const settingsListScrollRef = useRef(0);
    const returnSection = useRef<MobileSettingsSection | null>(null);
    const viewTransitionRef = useRef<ControlCenterViewTransition | null>(null);
    const settingsScrollSurface = useCallback((): HTMLElement | null => {
        const list = settingsPanelRef.current ?? settingsListRef.current;
        return list === null ? null : closestScrollableSettingsSurface(list);
    }, []);
    const applyDestinationScroll = useCallback((destination: ControlCenterTab): void => {
        const surface = settingsScrollSurface();
        if (surface === null) return;
        surface.scrollTop = destinationScrollTop(
            destination,
            settingsListScrollRef.current,
        );
    }, [settingsScrollSurface]);
    useEffect(() => {
        if (!open) {
            viewTransitionRef.current?.skipTransition();
            viewTransitionRef.current = null;
            return;
        }
        const openingTab = desktop ? initialTab : "settings";
        setTab(openingTab);
        setRenderedTab(openingTab);
        setTabPanelVisible(true);
        setMobileSettingsSection(initialMobileSettingsSection(initialTab, initialSection));
        setFontOpen(false);
        settingsListScrollRef.current = 0;
    }, [desktop, open, initialTab, initialSection]);
    const changeMobileSettingsSection = useCallback((next: MobileSettingsSection | null): void => {
        const surface = settingsScrollSurface();
        if (mobileSettingsSection === null && next !== null && surface !== null) {
            settingsListScrollRef.current = surface.scrollTop;
            settingsListScrollRef.current = nextSavedSettingsScroll(
                tab,
                settingsListScrollRef.current,
                settingsListScrollRef.current,
            );
        }
        if (next === null) returnSection.current = mobileSettingsSection;
        setMobileSettingsSection(next);
    }, [mobileSettingsSection, settingsScrollSurface]);
    useLayoutEffect(() => {
        if (!open || desktop || tab !== "settings") return;
        const surface = settingsScrollSurface();
        if (surface === null) return;
        if (mobileSettingsSection === null && returnSection.current) {
            settingsListRef.current?.querySelector<HTMLElement>(`[data-mobile-settings-route="${returnSection.current}"]`)?.focus({ preventScroll: true });
            returnSection.current = null;
        }
        surface.scrollTop = mobileSettingsSection === null
            ? settingsListScrollRef.current
            : 0;
    }, [desktop, mobileSettingsSection, open, settingsScrollSurface, tab]);
    useLayoutEffect(() => {
        if (!open || !tabPanelVisible || renderedTab !== tab) return;
        applyDestinationScroll(renderedTab);
    }, [applyDestinationScroll, open, renderedTab, tab, tabPanelVisible]);
    useEffect(() => {
        if (!open || desktop) return undefined;
        const doc = globalThis.document;
        const viewport = globalThis.visualViewport;
        let raf = 0;
        let timers: number[] = [];
        const clearTimers = (): void => {
            for (const timer of timers) globalThis.clearTimeout(timer);
            timers = [];
        };
        const revealFocusedSetting = (): void => {
            raf = 0;
            const panel = settingsListRef.current;
            const active = doc.activeElement;
            if (
                panel === null || !isSettingsTextEntryTarget(active) ||
                !panel.contains(active)
            ) return;
            const surface = closestScrollableSettingsSurface(panel);
            const sheet = surface.closest<HTMLElement>(
                "[data-detent-sheet='true']",
            );
            const navigation = sheet?.querySelector<HTMLElement>(
                "[data-mobile-settings-navigation]",
            );
            if (navigation === undefined || navigation === null) return;
            const field = active.closest<HTMLElement>(".MuiFormControl-root") ?? active;
            const surfaceBounds = surface.getBoundingClientRect();
            const topClearance = Number.parseFloat(getComputedStyle(surface).scrollPaddingTop) || 0;
            const delta = settingsFocusRevealDelta(
                field.getBoundingClientRect(),
                {
                    top: surfaceBounds.top + topClearance,
                    bottom: Math.min(
                        surfaceBounds.bottom,
                        navigation.getBoundingClientRect().top,
                    ),
                },
            );
            if (Math.abs(delta) < 0.5) return;
            surface.scrollBy({ top: delta, behavior: "auto" });
        };
        const queueReveal = (): void => {
            if (raf !== 0) globalThis.cancelAnimationFrame(raf);
            raf = globalThis.requestAnimationFrame(revealFocusedSetting);
        };
        const scheduleReveal = (): void => {
            queueReveal();
            clearTimers();
            timers = [120, 300, 550].map((delay) =>
                globalThis.setTimeout(revealFocusedSetting, delay)
            );
        };
        const onFocusIn = (event: FocusEvent): void => {
            const panel = settingsListRef.current;
            if (
                panel !== null && panel.contains(event.target as Node) &&
                isSettingsTextEntryTarget(event.target)
            ) scheduleReveal();
        };
        doc.addEventListener("focusin", onFocusIn);
        viewport?.addEventListener("resize", scheduleReveal);
        globalThis.addEventListener(KEYBOARD_INSET_CHANGED_EVENT, scheduleReveal);
        if (isSettingsTextEntryTarget(doc.activeElement)) scheduleReveal();
        return () => {
            doc.removeEventListener("focusin", onFocusIn);
            viewport?.removeEventListener("resize", scheduleReveal);
            globalThis.removeEventListener(KEYBOARD_INSET_CHANGED_EVENT, scheduleReveal);
            clearTimers();
            if (raf !== 0) globalThis.cancelAnimationFrame(raf);
        };
    }, [desktop, mobileSettingsSection, open]);
    const composerDebug = useComposerDebugSetting();
    const reading = useReadingSettings();
    // Font picker is collapsed by default (the 7 preview cards otherwise fill the
    // screen); the collapsed summary still shows the current face. Resets to
    // collapsed each time Settings opens — the desired compact default.
    const selectedFont = getFontPreset(reading.fontVariant);
    // Shared card style for both the collapsed summary and the expanded list.
    const fontCardSx = (active: boolean): SxProps<Theme> => ({
        cursor: "pointer",
        borderRadius: 1,
        border: 2,
        borderColor: active ? "primary.main" : "divider",
        px: 1.5,
        py: 1,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 1,
        transition: "border-color 0.15s ease",
        "&:hover": { borderColor: active ? "primary.main" : "text.secondary" },
    });
    // Surface policy for this content-heavy modal:
    // - phones (<768px) stay a bottom sheet even with a fine pointer;
    // - portrait/mid-size touch tablets (<1024px, coarse pointer) keep the
    //   touch-native sheet;
    // - landscape tablets and desktop windows (>=1024px), plus pointer-driven
    //   devices from 768px up, use the centered dialog.
    const useSheetSurface = useMediaQuery(
        "(max-width: 767.95px), (min-width: 768px) and (max-width: 1023.95px) and (pointer: coarse)",
    );
    useEffect(() => {
        if (!open || tabPanelVisible) return undefined;
        const reducedMotion = globalThis.matchMedia(
            "(prefers-reduced-motion: reduce)",
        ).matches;
        let firstFrame = 0;
        let secondFrame = 0;
        let swapTimer: number | null = null;
        const mountSelectedPanel = (): void => {
            setRenderedTab(tab);
            firstFrame = globalThis.requestAnimationFrame(() => {
                applyDestinationScroll(tab);
                secondFrame = globalThis.requestAnimationFrame(() => {
                    setTabPanelVisible(true);
                    applyDestinationScroll(tab);
                });
            });
        };
        if (desktop && !reducedMotion) {
            swapTimer = globalThis.setTimeout(
                mountSelectedPanel,
                CONTROL_CENTER_PANEL_EXIT_MS,
            );
        } else {
            // Touch and reduced-motion surfaces keep the existing two-frame
            // deferral, but do not wait for or render an animation.
            firstFrame = globalThis.requestAnimationFrame(() => {
                secondFrame = globalThis.requestAnimationFrame(() => {
                    setRenderedTab(tab);
                    setTabPanelVisible(true);
                    applyDestinationScroll(tab);
                });
            });
        }
        return () => {
            if (swapTimer !== null) globalThis.clearTimeout(swapTimer);
            if (firstFrame !== 0) globalThis.cancelAnimationFrame(firstFrame);
            if (secondFrame !== 0) globalThis.cancelAnimationFrame(secondFrame);
        };
    }, [applyDestinationScroll, desktop, open, tab, tabPanelVisible]);
    if (desktop) {
        return (
            <>
                <DesktopThemeShortcutHost />
                {open && (
                    <DesktopSettingsLayer initialTab={initialTab} initialSection={initialSection}
                        themeMode={themeMode} onSetThemeMode={onSetThemeMode}
                        providerIntent={initialProviderIntent} onClose={onClose} />
                )}
            </>
        );
    }
    // The reader's exit animation can keep the Sheet alive. Stop operator
    // evidence reads as soon as the Settings route closes.
    const evidenceClosed = !open &&
        (mobileSettingsSection === "observability" || mobileSettingsSection === "logs" || mobileSettingsSection === "upgrades");
    return (
        <>
        <CardAccess.Provider value={access}>
        <Sheet
            open={open}
            onClose={onClose}
            forceSheet={useSheetSurface}
            wide
            cover
            portal
            hideMobileTitle={!desktop}
            desktopMaxWidth={1440}
            desktopFill={desktop}
            mobileDismiss={desktop ? "footer" : "none"}
            actions={!desktop
                ? (
                    <MobileSettingsNavigation section={mobileSettingsSection}
                        onBack={(): void => changeMobileSettingsSection(null)} onClose={onClose} />
                )
                : undefined}
        >
            <GlobalStyles styles={controlCenterViewTransitionStyles} />
            {!tabPanelVisible || evidenceClosed ? null : renderedTab !== "settings" && heldSettings(renderedTab) ? <Notice tone="neutral">{heldSettings(renderedTab)}</Notice> : renderedTab === "notifications" ? <NotificationSettingsContent /> : renderedTab === "providers" ? <ProvidersContent providerIntent={initialProviderIntent} /> : renderedTab === "machines" ? <MachinesContent /> : renderedTab === "integration" ? <MatrixIntegrationSettings /> : renderedTab === "experiments" ? <ExperimentsPanel compact /> : renderedTab === "info" ? <InfoContent /> : (
            <MobileSettingsRoutesView
                settingsListRef={settingsListRef}
                mobileSettingsSection={mobileSettingsSection}
                changeMobileSettingsSection={changeMobileSettingsSection}
                themeMode={themeMode}
                onSetThemeMode={onSetThemeMode}
                reading={reading}
                selectedFont={selectedFont}
                fontOpen={fontOpen}
                setFontOpen={setFontOpen}
                fontCardSx={fontCardSx}
                composerDebug={composerDebug}
                initialProviderIntent={initialProviderIntent}
            />
            )}
        </Sheet>
        </CardAccess.Provider>
        </>
    );
}

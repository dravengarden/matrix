// The new-only adapter sets this flag before the page module loads. Keep the
// original copy for a standalone or joined page, including executable examples.
function label(original: string, replacement = "Matrix"): string {
  return '{globalThis.matrixOnlyNew === true ? ' + JSON.stringify(replacement) + ' : ' + JSON.stringify(original) + '}';
}

export function productName(file: string, source: string): string {
  if (!/cowboy/i.test(source)) return source;
  switch (file) {
    case "auth/ProductAuthGate.tsx":
    case "setup/MachineSetupPage.tsx":
      return source.replace(/^([ \t]+)cowboy$/gm, "$1" + label("cowboy"));
    case "auth/DeviceAuthorizationPage.tsx":
      return source.replace("COWBOY SECURITY", label("COWBOY SECURITY", "Matrix Security"));
    case "app/AppMainPaneBody.tsx":
      return source.replaceAll("managed by cowboy", "managed by " + label("cowboy"));
    case "settings/v4/OperationalSections.tsx":
      return source.replace(">cowboy ·", ">" + label("cowboy") + " ·");
    case "MachineProjects.tsx":
      return source.replace('placeholder="columbus/cowboy"', "placeholder=" + label("columbus/cowboy"));
    case "integration/CowboyIntegrationSettings.tsx":
      return source.replace(/ Legacy \/cowboy:&lt;skill&gt; aliases\s+still work\./,
        label(" Legacy /cowboy:<skill> aliases still work.", ""));
    case "store/state.ts":
    case "store/inbound.ts":
      return source.replace(/"cowboy (notice|error):"/g, '(globalThis.matrixOnlyNew === true ? "Matrix $1:" : "cowboy $1:")');
    default:
      return source;
  }
}

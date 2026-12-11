// Keep the preferred browser and file manager, and pin Konsole when available.
{
    const discoverAvailable = applicationExists("org.kde.discover.desktop");
    const konsoleAvailable = applicationExists("org.kde.konsole.desktop");
    const settings = "applications:systemsettings.desktop";
    const files = "preferred://filemanager";
    const browser = "preferred://browser";
    const previousDeskVMDefault = [settings, files, browser].join(",");

    if (!discoverAvailable || konsoleAvailable) {
        for (const panel of panels()) {
            for (const widget of panel.widgets()) {
                if (widget.type !== "org.kde.plasma.icontasks" && widget.type !== "org.kde.plasma.taskmanager") {
                    continue;
                }
                widget.currentConfigGroup = ["General"];
                const configured = widget.configKeys.indexOf("launchers") !== -1;
                if (configured && (!konsoleAvailable || widget.readConfig("launchers", "") !== previousDeskVMDefault)) {
                    continue;
                }
                const launchers = [settings];
                if (discoverAvailable && !configured) {
                    launchers.push("applications:org.kde.discover.desktop");
                }
                launchers.push(files);
                if (konsoleAvailable) {
                    launchers.push("applications:org.kde.konsole.desktop");
                }
                launchers.push(browser);
                widget.writeConfig("launchers", launchers);
            }
        }
    }
}

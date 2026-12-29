# AppRunner

**Run your local stack across multiple projects from one lightweight desktop app.** AppRunner hosts and manages development services on **macOS and Windows**, independently of your editor.

Keep your API, frontend and worker in separate repositories. Add them to one launch group, set the startup order and press **▶**. You can wait for the API to be ready before starting the frontend, search each service's logs and restart just the worker. Enable **Keep apps running when closed** to close AppRunner and reconnect later.

[Download AppRunner](https://github.com/DomHough/AppRunner/releases) · [Run your first project](#run-your-first-project) · [Launch groups](#start-services-in-order) · [Port conflicts](#find-a-port-conflict) · [Build from source](docs/development.md)

![AppRunner showing the Atlas API console, running web and worker configurations, Git branch and Docker Compose status](docs/images/console.png)

*Screenshots show the AppRunner interface with sample projects, logs and process data.*

## Why AppRunner?

When a feature spans three repositories, you might only need to edit one of them. AppRunner lets you open that one in your editor and run all three from the same window.

| Workflow | How you run several services |
| --- | --- |
| Command line | Start each service in its own terminal, or write and maintain a script to coordinate them. |
| [VS Code](https://code.visualstudio.com/docs/debugtest/tasks#_compound-tasks) | Define compound tasks in `tasks.json` and configure background problem matchers to signal when long-running tasks are ready. |
| [IntelliJ IDEA](https://www.jetbrains.com/help/idea/run-debug-multiple.html) | Use the IDE's run configurations and multi-launch tools to coordinate services while the IDE is open. |
| **AppRunner** | Pick services from any registered project, order them visually and manage them independently of your editor. Each service has its own console, environment and restart controls. |

Open **Ports** to see which process is blocking a service, or start Docker Compose dependencies from the service's header.

## Install

Choose a build from [Releases](https://github.com/DomHough/AppRunner/releases). Builds marked **Pre-release** are development versions.

| Platform | Download | Install |
| --- | --- | --- |
| macOS · Apple silicon or Intel | `AppRunner-macos-universal.dmg` | Open the disk image and drag the app into Applications. |
| Windows · x64 | `AppRunner-windows-x64-setup.exe` | Run the installer. The app uses WebView2. |

You may see **App Runner** in the installer or the operating system. Install the tools your project normally uses, such as a JDK, Node.js or Python. Docker is optional unless your services depend on it.

## Run your first project

1. Select **Add app** and choose a project folder. For a monorepo, choose the root folder.
2. Check the configurations listed under the app in the sidebar. AppRunner looks for Spring Boot (Maven or Gradle) and TanStack Start projects. If it finds neither, it creates a custom configuration for you to fill in.
3. Open **Settings** to review the working folder, command and environment. Use **+** beside the app's name to add another configuration.
4. Select **Run** for one service, or the double play button beside the app's name for the whole app. Follow startup in **Console**. When AppRunner detects a URL, select the address beside the service's name to open it in your browser.

For example, a single project called `Atlas` could have these three configurations:

| Configuration | Folder | How to run it |
| --- | --- | --- |
| API | `backend` | Spring Boot with the `local` profile |
| Web | `web` | TanStack Start using the project's dev script |
| Worker | `jobs` | Custom command → Python module → `worker` |

For a Python module, enter the module name alone. AppRunner looks for `.venv` or `venv` in the working folder and its parents. Custom commands also support Python scripts, executable commands and package scripts for npm, pnpm, Yarn and Bun.

In **Settings**, tick **Secret** when you add an environment variable to store its value in macOS Keychain or Windows Credential Manager. Use the lock button to move an existing plain value there. Other values are saved in `apps.json`.

## Start services in order

Select **New group** to combine configurations from different projects. Add the ones you need with **+**, use the arrows to set their order and select **Save**. Start the group with the play button in the sidebar.

In this example, **Local stack** starts the Atlas API, web app and worker, then the documentation preview from a separate repository.

![Edit group dialog with four configurations in launch order and the wait option enabled](docs/images/group.png)

With **Wait for each configuration to be ready** enabled, AppRunner watches for the configured startup message before moving on. A configuration without a readiness pattern counts as running immediately. A launch failure, crash or three-minute readiness timeout stops the sequence and shows an error. Stopping a member cancels the rest of the pending launches.

## Find a port conflict

Open **Ports** to compare configured ports with the ones each running process actually uses. AppRunner flags duplicate declarations, ports held by other processes and services listening on unexpected ports.

Here, the Beacon gateway needs port `9090`, but a Java process already holds it. Select **Move Gateway to 9091** to give it a free port, or check the process ID before stopping anything yourself.

When a service crashes because its port is taken, its console says so above the output and names what holds the port when AppRunner knows. Select **Run on port …** to save a free port and start the service on it.

![Ports view showing a conflict on 9090, the Java process holding the port and a button that moves the gateway to 9091](docs/images/ports.png)

## Work with a running project

| Task | Control |
| --- | --- |
| Share a failure without copying the whole log | **Console** → **Copy** → **Errors** or **Warnings**. Search and line wrapping are available per console. |
| Run a one-off command | **Terminal** for an interactive shell in the project folder. |
| Manage local dependencies | **Start services** or **Stop services** when a Compose file is detected. |
| Keep services alive when you close AppRunner | Enable **Keep apps running when closed**, then relaunch AppRunner before starting your services. |

By default, closing AppRunner stops the apps it launched. With the background host enabled, reopening AppRunner restores their status and recent console output. One-off terminals close with the window. Turn **Keep apps running when closed** off to stop managed services on the next close or update.

## Updates and development

**Production** is the default update channel. Choose **Development** to include prereleases. When updating with the background host connected and enabled, choose **Continue** to keep services running or **Terminate** to stop them.

AppRunner uses Tauri 2, Rust, React, TypeScript and xterm.js. See the [developer guide](docs/development.md) for build commands, tests, configuration paths, launch profiles and release signing.

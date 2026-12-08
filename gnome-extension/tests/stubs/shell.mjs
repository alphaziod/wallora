export class Global { get_window_actors() { return global.window_actors; } }
export class WindowTracker { get_window_app() { return null; } }
export class App { get_windows() { return []; } get_n_windows() { return 0; } }
export class AppSystem { get_running() { return []; } }
export default {Global, WindowTracker, App, AppSystem};

import java.io.File;
import java.lang.instrument.Instrumentation;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/**
 * The eyes of the lab. It enters a game that is already open, reads which screen is shown and where its
 * buttons are, and writes it to a file every second. The clicks are made outside, with the mouse, like
 * a player. It adds nothing to the instance and is not there while the game starts.
 *
 * It uses no table of names of Minecraft: only the names of six classes, which are public knowledge,
 * and the types and the order of their fields.
 */
public class Probe {
    static final String[] MC = {"net.minecraft.client.Minecraft", "net.minecraft.class_310"};
    static final String[] SCREEN = {"net.minecraft.client.gui.screens.Screen", "net.minecraft.class_437",
        "net.minecraft.client.gui.screen.Screen", "net.minecraft.client.gui.GuiScreen"};
    static final String[] WIDGET = {"net.minecraft.client.gui.components.AbstractWidget", "net.minecraft.class_339",
        "net.minecraft.client.gui.widget.Widget", "net.minecraft.client.gui.GuiButton"};
    static final String[] OVERLAY = {"net.minecraft.client.gui.screens.Overlay", "net.minecraft.class_4071",
        "net.minecraft.client.gui.LoadingGui"};
    static final String[] LEVEL = {"net.minecraft.client.multiplayer.ClientLevel", "net.minecraft.class_638",
        "net.minecraft.client.world.ClientWorld", "net.minecraft.client.multiplayer.WorldClient"};
    static final String[] PLAYER = {"net.minecraft.client.player.LocalPlayer", "net.minecraft.class_746",
        "net.minecraft.client.entity.player.ClientPlayerEntity", "net.minecraft.client.entity.EntityPlayerSP",
        "net.minecraft.client.entity.EntityClientPlayerMP"};
    static final String[] SELECT_WORLD = {"net.minecraft.client.gui.screens.worldselection.SelectWorldScreen",
        "net.minecraft.class_526", "net.minecraft.client.gui.screen.WorldSelectionScreen",
        "net.minecraft.client.gui.GuiWorldSelection", "net.minecraft.client.gui.GuiSelectWorld"};
    static final List<String> SET_SCREEN = Arrays.asList("setScreen", "method_1507", "func_147108_a", "m_91152_",
        "displayGuiScreen");

    static Instrumentation inst;
    static volatile String dir;
    static Object unsafe;
    static Class<?> mcClass, screenClass, widgetClass, overlayClass, levelClass, playerClass;
    static String note = "";

    public static void agentmain(String args, Instrumentation i) {
        try {
            start(args, i);
        } catch (Throwable e) {
            StringBuilder why = new StringBuilder();
            for (Throwable t = e; t != null; t = t.getCause()) why.append(t).append(' ').append(Arrays.toString(t.getStackTrace())).append('\n');
            try {
                Files.write(Paths.get(args, "failed.txt"), why.toString().getBytes(StandardCharsets.UTF_8));
            } catch (Throwable ignored) {
                // Then Attach says that it failed, without the reason.
            }
        }
    }

    /** For a game that does not let it in once it is open: it comes with the game and waits until the lab says. */
    public static void premain(final String args, final Instrumentation i) {
        Thread t = new Thread("lab-probe-waits") {
            public void run() {
                try {
                    while (!Files.exists(Paths.get(args, "go"))) Thread.sleep(1000);
                } catch (InterruptedException e) {
                    return;
                }
                agentmain(args, i);
            }
        };
        t.setDaemon(true);
        t.start();
    }

    static void start(String args, Instrumentation i) {
        boolean running = dir != null;
        dir = args;
        inst = i;
        if (running) return;
        Thread t = new Thread("lab-probe") {
            public void run() {
                while (true) {
                    String out;
                    try {
                        out = look();
                    } catch (Throwable e) {
                        out = "{\"error\":" + quote(String.valueOf(e) + " " + Arrays.toString(e.getStackTrace())) + "}";
                    }
                    try {
                        Path tmp = Paths.get(dir, "state.tmp");
                        Files.write(tmp, out.getBytes(StandardCharsets.UTF_8));
                        Files.move(tmp, Paths.get(dir, "state.json"), StandardCopyOption.REPLACE_EXISTING);
                    } catch (Throwable e) {
                        // Someone was reading it. The next one will do.
                    }
                    try {
                        Thread.sleep(1000);
                    } catch (InterruptedException e) {
                        return;
                    }
                }
            }
        };
        t.setDaemon(true);
        t.start();
    }

    // --- reading ------------------------------------------------------------------------------

    static Object get(Object o, Field f) {
        try {
            f.setAccessible(true);
            return f.get(o);
        } catch (Throwable closed) {
            try {
                if (unsafe == null) {
                    Field u = Class.forName("sun.misc.Unsafe").getDeclaredField("theUnsafe");
                    u.setAccessible(true);
                    unsafe = u.get(null);
                }
                Class<?> c = unsafe.getClass();
                boolean fixed = Modifier.isStatic(f.getModifiers());
                Object base = fixed ? c.getMethod("staticFieldBase", Field.class).invoke(unsafe, f) : o;
                long at = (Long) c.getMethod(fixed ? "staticFieldOffset" : "objectFieldOffset", Field.class).invoke(unsafe, f);
                Class<?> t = f.getType();
                String read = t == int.class ? "getInt" : t == boolean.class ? "getBoolean" : t.isPrimitive() ? null : "getObject";
                return read == null ? null : c.getMethod(read, Object.class, long.class).invoke(unsafe, base, at);
            } catch (Throwable e) {
                note = String.valueOf(e);
                return null;
            }
        }
    }

    static List<Field> fields(Class<?> from, Class<?> stop) {
        List<Field> out = new ArrayList<>();
        for (Class<?> c = from; c != null && c != Object.class; c = c.getSuperclass()) {
            try {
                for (Field f : c.getDeclaredFields()) if (!Modifier.isStatic(f.getModifiers())) out.add(f);
            } catch (Throwable e) {
                note = String.valueOf(e);
            }
            if (c == stop) break;
        }
        return out;
    }

    static Object ofType(Object owner, Class<?> owns, Class<?> type) {
        if (type == null) return null;
        for (Field f : fields(owns, owns)) if (type.isAssignableFrom(f.getType())) {
            Object v = get(owner, f);
            if (v != null) return v;
        }
        return null;
    }

    static Class<?> find(Map<String, Class<?>> all, String[] names) {
        for (String n : names) if (all.containsKey(n)) return all.get(n);
        return null;
    }

    /** A mod can load a second copy of the game that never runs: the one that counts has its instance. */
    static Object game() {
        if (mcClass == null || levelClass == null || playerClass == null || overlayClass == null || widgetClass == null
            || running(mcClass) == null) {
            Map<ClassLoader, Map<String, Class<?>>> copies = new IdentityHashMap<>();
            for (Class<?> c : inst.getAllLoadedClasses()) {
                String n = c.getName();
                if (n.startsWith("net.minecraft.")) copies.computeIfAbsent(c.getClassLoader(), l -> new HashMap<>()).put(n, c);
            }
            for (Map<String, Class<?>> all : copies.values()) {
                Class<?> found = find(all, MC);
                if (found == null || mcClass != null && running(found) == null) continue;
                mcClass = found;
                screenClass = find(all, SCREEN);
                widgetClass = find(all, WIDGET);
                overlayClass = find(all, OVERLAY);
                levelClass = find(all, LEVEL);
                playerClass = find(all, PLAYER);
            }
        }
        return mcClass == null ? null : running(mcClass);
    }

    static Object running(Class<?> game) {
        for (Field f : game.getDeclaredFields())
            if (Modifier.isStatic(f.getModifiers()) && f.getType() == game) {
                Object v = get(null, f);
                if (v != null) return v;
            }
        return null;
    }

    static final String KEY = "[a-z][A-Za-z0-9_-]*(\\.[A-Za-z0-9_-]+)+";

    /** The translation key of a text of the game, however deep it keeps it. */
    static String key(Object o, int depth) {
        if (o == null || depth > 2 || o instanceof String) return null;
        for (Field f : fields(o.getClass(), null)) {
            if (f.getType() == String.class) {
                Object v = get(o, f);
                if (v != null && ((String) v).matches(KEY)) return (String) v;
            }
        }
        for (Field f : fields(o.getClass(), null)) {
            if (f.getType().isPrimitive() || !f.getType().getName().startsWith("net.minecraft.")) continue;
            String k = key(get(o, f), depth + 1);
            if (k != null) return k;
        }
        return null;
    }

    static String text(Object o) {
        if (o == null) return null;
        if (o instanceof String) return (String) o;
        String best = null;
        for (Class<?> c = o.getClass(); c != null && best == null; c = c.getSuperclass()) {
            List<Class<?>> where = new ArrayList<>(Arrays.asList(c.getInterfaces()));
            where.add(0, c);
            for (Class<?> w : where) for (Method m : w.getDeclaredMethods()) {
                if (m.getReturnType() != String.class || m.getParameterTypes().length != 0
                    || Modifier.isStatic(m.getModifiers()) || m.getName().equals("toString")) continue;
                try {
                    m.setAccessible(true);
                    String s = (String) m.invoke(o);
                    if (s != null && !s.isEmpty() && (best == null || best.matches(KEY))) best = s;
                } catch (Throwable e) {
                    note = String.valueOf(e);
                }
            }
        }
        return best;
    }

    static boolean isText(Class<?> t) {
        String n = t.getName();
        return n.equals("net.minecraft.class_2561") || n.endsWith(".Component") || n.endsWith("ITextComponent")
            || n.endsWith("MutableComponent") || n.equals("net.minecraft.class_5250");
    }

    static void walk(Object o, int depth, List<Object> widgets, Map<Object, Integer> depths, Set<Object> seen) {
        if (o == null || depth > 4 || seen.size() > 6000 || !seen.add(o)) return;
        if (widgetClass != null && widgetClass.isInstance(o)) {
            widgets.add(o);
            depths.put(o, depth);
        }
        if (o instanceof Map) o = ((Map<?, ?>) o).values();
        if (o instanceof Collection || o instanceof Object[]) {
            Object[] items;
            try {
                items = o instanceof Object[] ? (Object[]) o : ((Collection<?>) o).toArray();
            } catch (Throwable changing) {
                return;
            }
            for (int i = 0; i < Math.min(items.length, 300); i++) walk(items[i], depth, widgets, depths, seen);
            return;
        }
        String n = o.getClass().getName();
        if (n.startsWith("java.") || n.startsWith("jdk.") || n.startsWith("sun.") || mcClass.isInstance(o)) return;
        for (Field f : fields(o.getClass(), null)) {
            Class<?> t = f.getType();
            boolean list = Collection.class.isAssignableFrom(t) || Map.class.isAssignableFrom(t) || (t.isArray() && !t.getComponentType().isPrimitive());
            boolean widget = widgetClass != null && widgetClass.isAssignableFrom(t);
            if (list || widget) walk(get(o, f), depth + 1, widgets, depths, seen);
        }
    }

    /** The field of the game that holds its screen: official, Fabric's, Forge's and old Forge's name. */
    static final List<String> SCREEN_FIELD = Arrays.asList("screen", "field_1755", "f_91080_", "field_71462_r");

    /** Mods add fields of theirs with other screens, like the last one: the one of the game goes first. */
    static Object screen(Object mc) {
        if (screenClass == null) return null;
        List<Object[]> places = new ArrayList<>();
        places.add(new Object[] {mc, mcClass});
        // Newer games may keep it one step inside.
        for (Field f : fields(mcClass, mcClass)) {
            String t = f.getType().getName();
            Object in = t.endsWith(".Gui") || t.endsWith("ScreenManager") ? get(mc, f) : null;
            if (in != null) places.add(new Object[] {in, f.getType()});
        }
        for (Object[] p : places)
            for (Field f : fields((Class<?>) p[1], (Class<?>) p[1]))
                if (SCREEN_FIELD.contains(f.getName()) && screenClass.isAssignableFrom(f.getType())) return get(p[0], f);
        for (Object[] p : places) {
            Object s = ofType(p[0], (Class<?>) p[1], screenClass);
            if (s != null) return s;
        }
        return null;
    }

    static String look() throws Exception {
        note = "";
        Object mc = game();
        StringBuilder b = new StringBuilder("{\"at\":").append(System.currentTimeMillis());
        b.append(",\"game\":").append(mc != null);
        if (mc != null) {
            Object screen = screen(mc);
            Object overlay = ofType(mc, mcClass, overlayClass);
            b.append(",\"level\":").append(ofType(mc, mcClass, levelClass) != null);
            b.append(",\"player\":").append(ofType(mc, mcClass, playerClass) != null);
            b.append(",\"overlay\":").append(overlay == null ? "null" : quote(overlay.getClass().getName()));
            b.append(",\"frozen_ms\":").append(ping(mc));
            Path cmd = Paths.get(dir, "open_worlds");
            if (Files.exists(cmd)) {
                Files.delete(cmd);
                openWorlds(mc, screen);
            }
            Path press = Paths.get(dir, "press");
            if (Files.exists(press)) {
                String[] at = new String(Files.readAllBytes(press), StandardCharsets.UTF_8).trim().split(" ");
                Files.delete(press);
                if (screen != null) press(mc, screen, Double.parseDouble(at[0]), Double.parseDouble(at[1]));
            }
            if (screen == null) b.append(",\"screen\":null");
            else {
                List<String> line = new ArrayList<>();
                for (Class<?> c = screen.getClass(); c != null && c != Object.class; c = c.getSuperclass()) line.add(quote(c.getName()));
                b.append(",\"screen\":").append(line);
                int[] size = new int[2];
                int n = 0;
                Object title = null;
                for (Field f : fields(screenClass, screenClass)) {
                    if (f.getType() == int.class && n < 2) size[n++] = (Integer) get(screen, f);
                    if (title == null && isText(f.getType())) title = get(screen, f);
                }
                b.append(",\"size\":[").append(size[0]).append(',').append(size[1]).append(']');
                b.append(",\"title\":").append(quote(text(title))).append(",\"title_key\":").append(quote(key(title, 0)));
                final Map<Object, Integer> depth = new IdentityHashMap<>();
                List<Object> found = new ArrayList<>();
                walk(screen, 0, found, depth, Collections.newSetFromMap(new IdentityHashMap<Object, Boolean>()));
                // The nearest first; at the same distance, in the order of the game.
                Collections.sort(found, new Comparator<Object>() {
                    public int compare(Object x, Object y) {
                        return depth.get(x) - depth.get(y);
                    }
                });
                List<String> ws = new ArrayList<>();
                for (Object w : found) if (ws.size() < 80) ws.add(widget(w, depth.get(w)));
                b.append(",\"widgets\":").append(ws);
            }
        }
        return b.append(",\"note\":").append(quote(note)).append('}').toString();
    }

    /** Since 1.7 the first four numbers of a button are its width, height, x and y. */
    static String widget(Object w, int depth) {
        int[] box = new int[4];
        int n = 0;
        Object label = null, id = null;
        List<String> flags = new ArrayList<>();
        for (Field f : fields(widgetClass, widgetClass)) {
            Class<?> t = f.getType();
            if (t == int.class) {
                Object v = get(w, f);
                if (n < 4) box[n++] = v == null ? 0 : (Integer) v;
                else if (id == null) id = v;
            } else if (t == boolean.class && flags.size() < 4) flags.add(String.valueOf(get(w, f)));
            else if (label == null && (isText(t) || t == String.class)) label = get(w, f);
        }
        // Mods that rearrange the menus change what the game asks for, not the fields.
        box[2] = asked(w, box[2], "getX", "method_46426", "m_252754_");
        box[3] = asked(w, box[3], "getY", "method_46427", "m_252907_");
        String s = text(label);
        return "{\"c\":" + quote(w.getClass().getName()) + ",\"d\":" + depth + ",\"x\":" + box[2] + ",\"y\":" + box[3]
            + ",\"w\":" + box[0] + ",\"h\":" + box[1] + ",\"id\":" + id + ",\"flags\":" + flags
            + ",\"key\":" + quote(key(label, 0)) + ",\"text\":" + quote(s == null ? null : s.replaceAll("\u00a7.", "")) + "}";
    }

    /** The number that a method of the button gives, by the names of each kind of game (since 1.19.4). */
    static int asked(Object w, int otherwise, String... names) {
        for (Method m : widgetClass.getDeclaredMethods()) {
            if (m.getReturnType() != int.class || m.getParameterTypes().length != 0 || !Arrays.asList(names).contains(m.getName())) continue;
            try {
                m.setAccessible(true);
                return (Integer) m.invoke(w);
            } catch (Throwable e) {
                note = String.valueOf(e);
            }
        }
        return otherwise;
    }

    // --- the only thing that it does by itself ------------------------------------------------

    /** For menus without the button: opens the list of worlds, as the button does. */
    static void openWorlds(final Object mc, final Object from) {
        try {
            Class<?> c = null;
            for (String n : SELECT_WORLD) try {
                c = Class.forName(n, false, mcClass.getClassLoader());
                break;
            } catch (Throwable missing) {
                // Another version.
            }
            Method set = null;
            for (Method m : mcClass.getDeclaredMethods())
                if (SET_SCREEN.contains(m.getName()) && m.getParameterTypes().length == 1) set = m;
            if (c == null || set == null) {
                note = "no way to open the worlds: " + c + " " + set;
                return;
            }
            final Constructor<?> make = c.getDeclaredConstructor(screenClass);
            make.setAccessible(true);
            final Method show = set;
            show.setAccessible(true);
            Runnable r = new Runnable() {
                public void run() {
                    try {
                        show.invoke(mc, make.newInstance(from));
                    } catch (Throwable e) {
                        e.printStackTrace();
                    }
                }
            };
            onGame(mc, r);
        } catch (Throwable e) {
            note = "worlds: " + e;
        }
    }

    static final List<String> CLICKED = Arrays.asList("mouseClicked", "method_25402", "m_6375_", "func_231044_a_", "func_73864_a");

    /** For when the mouse of the virtual screen does not reach the game: the same click, given to the screen. */
    static void press(Object mc, final Object screen, final double x, final double y) {
        for (Class<?> c = screen.getClass(); c != null; c = c.getSuperclass()) {
            List<Class<?>> where = new ArrayList<>(Arrays.asList(c.getInterfaces()));
            where.add(0, c);
            for (Class<?> w : where) for (final Method m : w.getDeclaredMethods()) {
                if (!CLICKED.contains(m.getName()) || Modifier.isAbstract(m.getModifiers()) || Modifier.isStatic(m.getModifiers())) continue;
                Class<?>[] t = m.getParameterTypes();
                final Object[] with;
                try {
                    if (t.length == 3 && t[0] == double.class && t[2] == int.class) with = new Object[] {x, y, 0};
                    else if (t.length == 3 && t[0] == int.class) with = new Object[] {(int) x, (int) y, 0};
                    else if (t.length == 2 && t[1] == boolean.class) with = new Object[] {event(t[0], x, y), false};
                    else continue;
                    m.setAccessible(true);
                } catch (Throwable e) {
                    note = "press: " + e;
                    continue;
                }
                onGame(mc, new Runnable() {
                    public void run() {
                        try {
                            m.invoke(screen, with);
                        } catch (Throwable e) {
                            e.printStackTrace();
                        }
                    }
                });
                return;
            }
        }
        note = "no way to press";
    }

    /** Since 1.21.9 a click is an object: (x, y, (button, modifiers)). */
    static Object event(Class<?> type, double x, double y) throws Exception {
        for (Constructor<?> k : type.getDeclaredConstructors()) {
            Class<?>[] t = k.getParameterTypes();
            if (t.length == 3 && t[0] == double.class && t[1] == double.class)
                for (Constructor<?> in : t[2].getDeclaredConstructors())
                    if (in.getParameterTypes().length == 2 && in.getParameterTypes()[0] == int.class) {
                        k.setAccessible(true);
                        in.setAccessible(true);
                        return k.newInstance(x, y, in.newInstance(0, 0));
                    }
        }
        throw new IllegalArgumentException(type.getName());
    }

    static boolean onGame(Object mc, Runnable r) {
        try {
            if (mc instanceof java.util.concurrent.Executor) {
                ((java.util.concurrent.Executor) mc).execute(r);
                return true;
            }
            for (Method m : mcClass.getMethods())
                if (m.getParameterTypes().length == 1 && m.getParameterTypes()[0] == Runnable.class) {
                    m.invoke(mc, r);
                    return true;
                }
        } catch (Throwable e) {
            note = "game: " + e;
        }
        return false;
    }

    static volatile long asked, answered = 1;

    /** For how long the game does not get to its own tasks: a frozen window looks fine from outside. */
    static long ping(Object mc) {
        long now = System.currentTimeMillis();
        if (answered < asked) return now - asked;
        Runnable r = new Runnable() {
            public void run() {
                answered = System.currentTimeMillis();
            }
        };
        asked = now;
        if (!onGame(mc, r)) answered = now;
        return 0;
    }

    static String quote(String s) {
        if (s == null) return "null";
        StringBuilder b = new StringBuilder("\"");
        for (char c : (s.length() > 400 ? s.substring(0, 400) : s).toCharArray()) {
            if (c == '"' || c == '\\') b.append('\\').append(c);
            else if (c < 32 || c > 126) b.append(String.format("\\u%04x", (int) c));
            else b.append(c);
        }
        return b.append('"').toString();
    }
}

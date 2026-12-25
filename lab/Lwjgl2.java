import org.lwjgl.opengl.*;
public class Lwjgl2 {
  public static void main(String[] a) throws Exception {
    Display.setDisplayMode(new DisplayMode(320, 240)); Display.setTitle("lwjgl2");
    Display.create(); System.out.println("created " + GL11.glGetString(GL11.GL_VERSION));
    for (int i = 0; i < 100; i++) { GL11.glClear(GL11.GL_COLOR_BUFFER_BIT); Display.update(); Display.sync(60); }
    Display.destroy(); System.out.println("DONE"); System.exit(0);
  }
}

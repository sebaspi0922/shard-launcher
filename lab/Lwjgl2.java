import org.lwjgl.opengl.*;
import org.lwjgl.input.*;
import java.awt.Canvas; import java.awt.Dimension; import java.awt.Frame; import java.awt.Robot;
public class Lwjgl2 {
  static void loop(String what) throws Exception {
    Robot r = null;
    try { r = new Robot(); } catch (Throwable t) { System.out.println(what + " robot: " + t); }
    int keys = 0, moves = 0;
    for (int i = 0; i < 240; i++) {
      GL11.glClear(GL11.GL_COLOR_BUFFER_BIT); Display.update(); Display.sync(60);
      if (r != null && i > 60 && i % 10 == 0) { r.mouseMove(Display.getX() + 60 + i, Display.getY() + 100); }
      if (r != null && i > 60 && i % 20 == 0) { r.keyPress(java.awt.event.KeyEvent.VK_A); r.keyRelease(java.awt.event.KeyEvent.VK_A); }
      while (Keyboard.next()) keys++;
      while (Mouse.next()) moves++;
    }
    System.out.println(what + " active=" + Display.isActive() + " visible=" + Display.isVisible() + " keyEvents=" + keys + " mouseEvents=" + moves);
  }
  public static void main(String[] a) throws Exception {
    Display.setDisplayMode(new DisplayMode(640, 480));
    if (a[0].equals("plain")) {
      Display.create(); loop("plain"); Display.destroy();
    } else {
      System.out.println("creating the AWT frame");
      Frame f = new Frame("old"); Canvas c = new Canvas(); c.setPreferredSize(new Dimension(640, 480)); f.add(c); f.pack(); f.setVisible(true);
      System.out.println("frame visible=" + f.isShowing());
      Display.setParent(c); Display.create(); loop("frame"); Display.destroy();
    }
    System.out.println("DONE"); System.exit(0);
  }
}

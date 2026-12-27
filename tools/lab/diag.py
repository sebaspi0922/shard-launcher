"""Prints, on every frame, which texts the renderer holds as changed. Only for the lab."""
import glob, os, shutil
src = glob.glob(os.path.join(os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo"), "registry/src/*/"))
def find(n): return next(p for s in src for p in glob.glob(s + n))
for n in ("i-slint-core-1.19.1", "i-slint-renderer-software-1.19.1"):
    shutil.rmtree("patched/" + n, ignore_errors=True); shutil.copytree(find(n), "patched/" + n)
def sub(path, old, new):
    s = open(path, encoding="utf8").read(); assert s.count(old) == 1, (path, old, s.count(old))
    open(path, "w", encoding="utf8", newline="\n").write(s.replace(old, new))
p = "patched/i-slint-core-1.19.1/partial_renderer.rs"
sub(p, "                let rendering_data = item.cached_rendering_data_offset();\n                let mut cache = self.cache.borrow_mut();\n", """                let rendering_data = item.cached_rendering_data_offset();
                let mut cache = self.cache.borrow_mut();
                {
                    let text = crate::properties::evaluate_no_tracking(|| {
                        ItemRef::downcast_pin::<crate::items::ComplexText>(item).map(|t| t.text())
                            .or_else(|| ItemRef::downcast_pin::<crate::items::SimpleText>(item).map(|t| t.text()))
                    });
                    if let Some(text) = text.filter(|t| t.len() > 5) {
                        let e = rendering_data.get_entry(&mut cache).map(|e| e.tracker.as_ref().map(|t| t.is_dirty()));
                        std::eprintln!("DIAG text {index} {text:?} entry={e:?} rect={new_screen_rect:?}");
                    }
                }
""")
sub(p, "        if self.force_screen_refresh.take() {\n            partial_renderer.dirty_region = screen_region.into();", "        std::eprintln!(\"DIAG region {:?} full={}\", partial_renderer.dirty_region, self.force_screen_refresh.get());\n        if self.force_screen_refresh.take() {\n            partial_renderer.dirty_region = screen_region.into();")
p = "patched/i-slint-renderer-software-1.19.1/lib.rs"
sub(p, "        match self.repaint_buffer_type.get() {\n            RepaintBufferType::NewBuffer => {\n                // NewBuffer always", "        std::eprintln!(\"DIAG frame {:?}\", self.repaint_buffer_type.get());\n        match self.repaint_buffer_type.get() {\n            RepaintBufferType::NewBuffer => {\n                // NewBuffer always")
c = open("Cargo.toml", encoding="utf8").read()
if "patched/" not in c:
    open("Cargo.toml", "a", encoding="utf8", newline="\n").write('\n[patch.crates-io]\ni-slint-core = { path = "patched/i-slint-core-1.19.1" }\ni-slint-renderer-software = { path = "patched/i-slint-renderer-software-1.19.1" }\n')

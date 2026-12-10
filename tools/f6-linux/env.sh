# Entorno para las herramientas extraídas sin sudo (preparar.sh) en $F6/root.
export F6=${F6:-$HOME/f6-tools}
R=$F6/root
export PATH=$R/usr/bin:$HOME/.cargo/bin:$PATH
export LD_LIBRARY_PATH=$R/usr/lib/x86_64-linux-gnu
export GI_TYPELIB_PATH=$R/usr/lib/x86_64-linux-gnu/girepository-1.0
export PYTHONPATH=$R/usr/lib/python3/dist-packages
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}

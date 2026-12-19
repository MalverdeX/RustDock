# RustDock

Un dock para Windows 11 x64 escrito en Rust. Reúne accesos, ventanas abiertas, bandeja del sistema, sonido y red sin tener que mantener visible la barra de tareas.

**[Descargar el instalador para Windows x64](https://github.com/MalverdeX/RustDock/releases/latest)** · [Historial de versiones](https://github.com/MalverdeX/RustDock/releases) · [Reportar un problema](https://github.com/MalverdeX/RustDock/issues)

## Primeros pasos

1. Descarga **Instalar-RustDock.exe** desde Releases. El instalador no está firmado digitalmente. Comprueba su SHA-256 antes de usarlo.
2. Abre RustDock desde Inicio. La primera vez se incluye el Explorador de Windows. Puedes arrastrar archivos .exe, accesos .lnk y carpetas al dock.
3. Haz clic derecho en el dock para cambiar el tamaño, activar el inicio automático o mostrar la barra de Windows. Al salir del dock se restaura la barra.
4. Haz clic en el reloj para ver la conexión de red y ajustar el volumen. La rueda sobre el altavoz también controla el sonido.

## Ventanas y bandeja

- Un clic minimiza o restaura la ventana. Al pasar el puntero sobre una aplicación con varias ventanas aparecen vistas previas.
- Arrastra iconos desde la bandeja al dock para dejarlos visibles. Para devolverlos, arrástralos a la flecha.
- **La cruz sobre un icono de la bandeja fuerza el cierre de su proceso.** Guarda los cambios antes de usarla. Las ventanas normales reciben una solicitud de cierre.

La compatibilidad de la bandeja y las animaciones depende de la versión de Windows, las características de la aplicación y sus permisos. El acceso a las aplicaciones protegidas puede estar limitado.

## Actualizar y quitar

Sal de RustDock desde el menú contextual antes de instalar otra versión. El instalador conserva las preferencias y no requiere administrador. Si necesitas recuperar la barra, abre Ejecutar con Win + R y ejecuta `"%LOCALAPPDATA%\RustDock\RustDock.exe" --exit`. Para quitarlo, desactiva el arranque automático, sal del dock y elimina su acceso de Inicio y la carpeta `%LOCALAPPDATA%\RustDock` si ya no necesitas tus preferencias.

## Desarrollo

En Windows x64 con Rust estable, Cargo, las herramientas de compilación de Windows y .NET Framework 4.8, ejecuta `.\build.ps1` desde PowerShell. El instalador queda en `dist`. Para las pruebas usa `cargo test --release --locked -- --test-threads=1` en una sesión interactiva de Windows. Algunas pruebas crean ventanas temporales. Puedes probar el instalador con `.\dist\Instalar-RustDock.exe --check`.

El dock usa Win32, DWM y Core Audio. El instalador de usuario es C#. Se incluye una adaptación del componente rf-tray de [RustyFiles](https://github.com/gelenmedya/rustyfiles), de Özer Güzel, bajo [licencia MIT](rf-tray/LICENSE). Consulta [los avisos de terceros](THIRD-PARTY.txt).

También puedes probar [RustWall](https://github.com/MalverdeX/RustWall) para usar videos de fondo.

## Licencia

El código propio de RustDock se distribuye bajo la [licencia MIT](LICENSE). Puedes usarlo, modificarlo y redistribuirlo conservando el aviso de copyright y el texto de la licencia. Los componentes de terceros conservan sus licencias originales.

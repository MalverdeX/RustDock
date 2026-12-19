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

## Instalación manual y desinstalación

Sal de RustDock desde el menú contextual antes de instalar otra versión. El instalador conserva las preferencias y no requiere administrador. Si necesitas recuperar la barra, abre Ejecutar con Win + R y ejecuta `"%LOCALAPPDATA%\RustDock\RustDock.exe" --exit`. Para quitarlo, desactiva el arranque automático, sal del dock y elimina su acceso de Inicio y la carpeta `%LOCALAPPDATA%\RustDock` si ya no necesitas tus preferencias.

## Actualizaciones desde la aplicación

Desde la versión 1.10.0, usa **Clic derecho en el dock → Buscar actualizaciones**. Si hay una versión más reciente, el botón muestra su número. Elige **Actualizar** para descargarla y reiniciar las aplicaciones que estaban activas. **Más tarde** conserva tu versión actual. Si usas una edición anterior a 1.10.0, instala esta versión manualmente una vez.

Mientras se usa la aplicación, un proceso temporal consulta la última versión estable de GitHub cada 12 horas. La consulta manual se puede hacer en cualquier momento. No se envían listas, archivos personales ni ajustes. El actualizador compara el tamaño y la huella SHA-256 con los metadatos de GitHub antes de abrir el instalador. Esa comprobación depende de la seguridad del repositorio y no sustituye una firma del editor.

## Desarrollo

En Windows x64 con Rust estable, Cargo, las herramientas de compilación de Windows y .NET Framework 4.8, ejecuta `.\build.ps1` desde PowerShell. El instalador queda en `dist`. Para las pruebas usa `cargo test --release --locked -- --test-threads=1` en una sesión interactiva de Windows. Algunas pruebas crean ventanas temporales. Puedes probar el instalador con `.\dist\Instalar-RustDock.exe --check`.

El dock usa Win32, DWM y Core Audio. El instalador de usuario es C#. Se incluye una adaptación del componente rf-tray de [RustyFiles](https://github.com/gelenmedya/rustyfiles), de Özer Güzel, bajo [licencia MIT](rf-tray/LICENSE). Consulta [los avisos de terceros](THIRD-PARTY.txt).

También puedes probar [RustWall](https://github.com/MalverdeX/RustWall) para usar videos de fondo.

### Publicar una actualización

1. Incrementa la versión de `Cargo.toml` con tres componentes numéricos. Actualiza `Cargo.lock` y confirma los cambios en Git.
2. Ejecuta `.\build.ps1` y prueba `.\dist\Instalar-RustDock.exe --check`. La compilación asigna la misma versión al actualizador.
3. Crea un borrador de GitHub Release con la etiqueta `vX.Y.Z` correspondiente al commit. Adjunta `Instalar-RustDock.exe` y `SHA256SUMS.txt` desde `dist`. Conserva el nombre exacto del instalador.
4. Publica la release estable como la más reciente. Los commits, borradores y versiones preliminares no activan actualizaciones.
5. Comprueba el archivo público ejecutando `.\dist\Actualizador.exe --verify`. La prueba descarga y verifica el instalador publicado sin ejecutarlo. El código de salida esperado es 0.

## Licencia

El código propio de RustDock se distribuye bajo la [licencia MIT](LICENSE). Puedes usarlo, modificarlo y redistribuirlo conservando el aviso de copyright y el texto de la licencia. Los componentes de terceros conservan sus licencias originales.

# auto-karaoke
_Create your own karaoke library of songs and sing!_

## Functionality
- Configuration of permissions for users
- Automatic audio separation to vocals and instrumental
- Auto-theme based on song cover
- Different animations
- Recording
- Find lyrics or run automatic lyrics creation

## Installation

### Linux or MacOS
1. Clone the repository and enter it
```bash
git clone https://github.com/HarinezumiDev/auto-karaoke && cd auto-karaoke
```
2. Build it from source (rust required)
```bash
cargo build --release
```
3. **VERY IMPORTANT FOR PUBLIC ACCESS:** Configure it:
  - Edit `config.toml`
  - Copy `.env` and configure it:
    ```bash
    cp .env.example .env
    ```
4. Run it…
   
  - directly:
  ```bash
  cargo run --release
  ```
  - or as a service on the server (systemd, runit, etc.)

## License 
The software is published under **Apache 2.0** license. You may use it for any purpose and edit it but you need to store LICENSE file. For more information read `LICENSE.txt`

